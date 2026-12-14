//! Fixes. Each records its undo in the journal before changing anything.
//! Fixes with nothing persistent to undo (restart/rescan/renew, adding a
//! driver package) don't journal: removing a driver again would only break WiFi.

use super::probes::{self, HOSTS};
use super::wlan::{self, Wlan};
use super::{Ctx, exe, ps, ps_json, q};
use crate::engine::{Fix, FixOutcome};
use crate::journal::{Journal, Undo};
use crate::winlogic::ps_items;
use serde_json::Value;
use std::time::Duration;
use FixOutcome::*;

pub const FIXES: &[Fix<Ctx>] = &[
    Fix { name: "enable_location", description: "Turn on Windows Location services (WiFi needs it on Windows 11)", run: enable_location },
    Fix { name: "start_wlan_service", description: "Start the WiFi service and set it to start automatically", run: start_wlan_service },
    Fix { name: "enable_device", description: "Enable the WiFi device in Device Manager", run: enable_device },
    Fix { name: "enable_driver_service", description: "Re-enable the WiFi driver service and restart the device", run: enable_driver_service },
    Fix { name: "restart_device", description: "Restart the WiFi device", run: restart_device },
    Fix { name: "rescan_devices", description: "Scan for hardware changes", run: rescan_devices },
    Fix { name: "reinstall_driver", description: "Reinstall the WiFi driver from the Autoheal vault or Windows driver store", run: reinstall_driver },
    Fix { name: "enable_adapter", description: "Enable the WiFi network adapter", run: enable_adapter },
    Fix { name: "airplane_off", description: "Turn airplane mode off (through Windows Settings, as the signed-in user)", run: airplane_off },
    Fix { name: "radio_on", description: "Switch the WiFi radio on", run: radio_on },
    Fix { name: "set_autoconnect", description: "Make the saved WiFi network connect automatically and connect now", run: set_autoconnect },
    Fix { name: "connect_wifi", description: "Connect to the WiFi network, asking for the password if needed", run: connect_wifi },
    Fix { name: "enable_ipv4", description: "Turn Internet Protocol v4 back on for WiFi", run: enable_ipv4 },
    Fix { name: "use_dhcp", description: "Replace a wrong fixed IP address with an automatic one (DHCP)", run: use_dhcp },
    Fix { name: "renew_dhcp", description: "Ask the router for a new network address", run: renew_dhcp },
    Fix { name: "remove_bad_routes", description: "Remove network routes that hijack internet traffic", run: remove_bad_routes },
    Fix { name: "disable_block_rules", description: "Disable firewall rules that block internet on WiFi", run: disable_block_rules },
    Fix { name: "reset_dns", description: "Set WiFi name lookup (DNS) back to automatic", run: reset_dns },
    Fix { name: "use_public_dns", description: "Use public DNS servers (1.1.1.1, 8.8.8.8) on WiFi", run: use_public_dns },
    Fix { name: "disable_proxy", description: "Turn off a proxy that does not work", run: disable_proxy },
    Fix { name: "clean_hosts", description: "Disable hosts file lines that redirect important websites (backup kept)", run: clean_hosts },
];

fn wait(secs: u64) {
    std::thread::sleep(Duration::from_secs(secs));
}

/// Journal first; a journal we can't write means we don't touch the machine.
macro_rules! record {
    ($j:expr, $fix:expr, $undo:expr) => {
        if let Err(e) = $j.record($fix, $undo) {
            return Failed(format!("Could not save the undo record, so nothing was changed ({e})."));
        }
    };
}

fn ps_or_fail(script: &str, what: &str) -> Result<(), FixOutcome> {
    ps(script).map(|_| ()).map_err(|e| Failed(format!("{what} failed: {e}")))
}

fn location_open(c: &Ctx) -> bool {
    c.wlan_guid().is_some_and(|g| Wlan::open().is_ok_and(|w| w.networks(&g).err() != Some(wlan::ACCESS_DENIED)))
}

/// Sets toggle switches on a Settings page via UI Automation, matching AutomationIds only (UI text is
/// localized; "A/B" = element B inside A). Same mechanism as lab/uitoggle.ps1. Location consent lives in
/// camsvc's database (registry edits are ignored) and airplane mode has no documented API, so the real
/// switch is the only faithful way.
const SETTINGS_UIA: &str = r#"$Uri='@URI@';$Ids='@IDS@';$State='@STATE@'
Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes
$AE=[Windows.Automation.AutomationElement]
function F($p,$id){if($p){$p.FindFirst('Descendants',(New-Object Windows.Automation.PropertyCondition($AE::AutomationIdProperty,$id)))}}
function W{$AE::RootElement.FindFirst('Children',(New-Object Windows.Automation.PropertyCondition($AE::ClassNameProperty,'ApplicationFrameWindow')))}
Start-Process $Uri;Start-Sleep 6
foreach($id in $Ids -split ','){$e=W;foreach($part in $id -split '/'){$e=F $e $part};$p=$null
 if($e -and $e.TryGetCurrentPattern([Windows.Automation.TogglePattern]::Pattern,[ref]$p) -and $p.Current.ToggleState.ToString() -ne $State){$p.Toggle();Start-Sleep 2
  $d=F (W) 'PrimaryButton';if($d){$d.GetCurrentPattern([Windows.Automation.InvokePattern]::Pattern).Invoke();Start-Sleep 2}}}
$w=W;if($w){$w.GetCurrentPattern([Windows.Automation.WindowPattern]::Pattern).Close()}"#;

const LOCATION_URI: &str = "ms-settings:privacy-location";
const LOCATION_ON: &str = "SystemSettings_CapabilityAccess_Location_SystemGlobal_ToggleSwitch/DialogToggle,SystemSettings_CapabilityAccess_Location_UserGlobal_ToggleSwitch,SystemSettings_CapabilityAccess_Location_ClassicGlobal_ToggleSwitch";
const LOCATION_MASTER: &str = "SystemSettings_CapabilityAccess_Location_SystemGlobal_ToggleSwitch/DialogToggle";
const AIRPLANE_URI: &str = "ms-settings:network-airplanemode";
const AIRPLANE: &str = "SystemSettings_Radio_IsAirplaneModeEnabled_SettingsApp_ToggleSwitch";

/// Script (run as SYSTEM) that runs SETTINGS_UIA in the signed-in user's desktop and waits for it.
pub(crate) fn settings_switch(uri: &str, ids: &str, on: bool) -> String {
    as_user(&SETTINGS_UIA.replace("@URI@", uri).replace("@IDS@", ids).replace("@STATE@", if on { "On" } else { "Off" }))
}

/// Script (run as SYSTEM) that runs `script` in the signed-in user's session through a one-shot scheduled
/// task and waits for it. Passed as -EncodedCommand so no script file can be swapped by another user.
/// Any user may create tasks in the root folder: a fixed name could be pre-created (and then owned) by someone
/// else, so each run uses a new name, registered with TASK_CREATE (2: fails if it exists) and an SD that only
/// SYSTEM and Administrators may change (the scheduler adds read-only access for the principal itself).
pub(crate) fn as_user(script: &str) -> String {
    // The elevated PowerShell gets the user's environment: modules only from System32, not from Documents.
    let script = format!("$env:PSModulePath = \"$env:SystemRoot\\System32\\WindowsPowerShell\\v1.0\\Modules\"\n{script}");
    let enc = super::base64(&script.encode_utf16().flat_map(u16::to_le_bytes).collect::<Vec<u8>>());
    format!(
        r#"$u = (Get-CimInstance Win32_ComputerSystem).UserName
if (-not $u) {{ throw 'nobody is signed in' }}
$s = New-Object -ComObject Schedule.Service; $s.Connect(); $f = $s.GetFolder('\')
$d = $s.NewTask(0); $d.Principal.UserId = $u; $d.Principal.LogonType = 3; $d.Principal.RunLevel = 1
$d.Settings.DisallowStartIfOnBatteries = $false; $d.Settings.StopIfGoingOnBatteries = $false
$x = $d.Actions.Create(0); $x.Path = "$env:SystemRoot\System32\WindowsPowerShell\v1.0\powershell.exe"
$x.Arguments = '-NoProfile -NonInteractive -ExecutionPolicy Bypass -WindowStyle Hidden -EncodedCommand {enc}'
$n = 'autoheal-settings-' + [guid]::NewGuid()
$null = $f.RegisterTaskDefinition($n, $d, 2, $u, $null, 3, 'D:P(A;;FA;;;SY)(A;;FA;;;BA)')
try {{ Start-ScheduledTask -TaskName $n; Start-Sleep 2
  for ($i = 0; $i -lt 40 -and (Get-ScheduledTask -TaskName $n).State -in 'Running','Queued'; $i++) {{ Start-Sleep 1 }}
  [int64](Get-ScheduledTaskInfo -TaskName $n).LastTaskResult
}} finally {{ Unregister-ScheduledTask -TaskName $n -Confirm:$false }}"#
    )
}

/// Runs `script` in the signed-in user's session and returns its exit code (`exit <n>`): the channel for the few
/// values only the user's session can read (foreground keyboard layout, display rotation). None: nobody signed in or
/// the task did not run.
pub(crate) fn user_code(script: &str) -> Option<i64> {
    ps(&as_user(script)).ok()?.lines().last()?.trim().parse().ok()
}

/// `script` in the signed-in user's session, waiting up to `secs` (an app's installer), elevated or with their normal
/// rights; its exit code. None: nobody is signed in or the task did not run.
pub fn user_code_for(script: &str, secs: u32, elevated: bool) -> Option<i64> {
    let s = as_user(script).replace("$i -lt 40", &format!("$i -lt {secs}"));
    let s = if elevated { s } else { s.replace("$d.Principal.RunLevel = 1", "$d.Principal.RunLevel = 0") };
    ps(&s).ok()?.lines().last()?.trim().parse().ok()
}

pub(crate) fn signed_in() -> bool {
    ps_json("@{u=(Get-CimInstance Win32_ComputerSystem).UserName}").is_ok_and(|u| u["u"].is_string())
}

// WlanSvc keeps the Location consent it saw when it started; it only honors a change after a restart.
const RESTART_WLANSVC: &str = "\nRestart-Service lfsvc -Force -EA SilentlyContinue; Restart-Service WlanSvc -Force";

fn enable_location(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    // Connected: WiFi needs nothing, and the WlanSvc restart below would drop the connection.
    if c.wlan_guid().is_some_and(|g| Wlan::open().is_ok_and(|w| w.is_connected(&g))) {
        return Skipped("WiFi is connected, so Location stays as it is.".into());
    }
    if !signed_in() {
        return Skipped("Nobody is signed in to Windows, so Location can't be switched on for you.".into());
    }
    record!(j, "enable_location", Undo::Ps { script: settings_switch(LOCATION_URI, LOCATION_MASTER, false) + RESTART_WLANSVC });
    if let Err(e) = ps_or_fail(&settings_switch(LOCATION_URI, LOCATION_ON, true), "Turning on Location") {
        return e;
    }
    // A switch flip usually takes effect within 20s; WlanSvc only notices the first enable after a restart.
    for restarted in [false, true] {
        if restarted {
            let _ = ps(RESTART_WLANSVC);
        }
        for _ in 0..20 {
            wait(1);
            if location_open(c) {
                return Applied("Turned on Location so Windows lets WiFi work.".into());
            }
        }
    }
    Failed("Tried to turn on Location, but Windows still blocks WiFi.".into())
}

fn airplane_off(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    if !signed_in() {
        return Skipped("Nobody is signed in, so airplane mode can't be switched off from the settings.".into());
    }
    record!(j, "airplane_off", Undo::Ps { script: settings_switch(AIRPLANE_URI, AIRPLANE, true) });
    if let Err(e) = ps_or_fail(&settings_switch(AIRPLANE_URI, AIRPLANE, false), "Turning off airplane mode") {
        return e;
    }
    wait(3);
    let on = c.wlan_guid().and_then(|g| Wlan::open().and_then(|w| w.radio(&g)).ok()).is_some_and(|r| r.iter().all(|p| p.0 && p.1));
    if on { Applied("Turned airplane mode off.".into()) } else { Failed("Airplane mode is off but WiFi is still off.".into()) }
}

fn start_wlan_service(_: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let v = ps_json("Get-Service WlanSvc | % { @{status=$_.Status.ToString(); start=$_.StartType.ToString()} }").unwrap_or_default();
    let start = v["start"].as_str().unwrap_or("Automatic");
    let stop = if v["status"] == "Running" { "" } else { "\nStop-Service WlanSvc -Force" };
    record!(j, "start_wlan_service", Undo::Ps { script: format!("Set-Service WlanSvc -StartupType {}{stop}", q(start)) });
    if let Err(e) = ps_or_fail("Set-Service WlanSvc -StartupType Automatic; Start-Service WlanSvc", "Starting the WiFi service") {
        return e;
    }
    wait(3);
    Applied("Started the WiFi service.".into())
}

/// Refuses device ids that belong to a non-WiFi adapter (Ethernet carries the lab's SSH).
fn wifi_device_id(c: &Ctx) -> Result<String, FixOutcome> {
    let id = c.device["id"].as_str().ok_or_else(|| Failed("WiFi device not found.".into()))?.to_string();
    let others = ps_json("@{p=@(Get-NetAdapter -IncludeHidden -EA SilentlyContinue | ? { $_.NdisPhysicalMedium -ne 9 } | % { $_.PnPDeviceID })}").unwrap_or_default();
    if probes::strings(&others["p"]).iter().any(|p| p.eq_ignore_ascii_case(&id)) {
        return Err(Failed(format!("Refusing to touch {id}: it is not the WiFi device.")));
    }
    Ok(id)
}

fn enable_device(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let id = match wifi_device_id(c) {
        Ok(i) => i,
        Err(e) => return e,
    };
    record!(j, "enable_device", Undo::Ps { script: format!("Disable-PnpDevice -InstanceId {} -Confirm:$false", q(&id)) });
    if let Err(e) = ps_or_fail(&format!("Enable-PnpDevice -InstanceId {} -Confirm:$false", q(&id)), "Enabling the WiFi device") {
        return e;
    }
    wait(5);
    Applied("Switched the WiFi hardware back on.".into())
}

fn pnp_restart(id: &str) -> FixOutcome {
    match exe("pnputil.exe", &["/restart-device", id]) {
        0 => {
            wait(5);
            Applied("Restarted the WiFi device.".into())
        }
        3010 => NeedsReboot("The WiFi device will work again after a restart.".into()),
        code => Failed(format!("Restarting the WiFi device failed (code {code}).")),
    }
}

fn enable_driver_service(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let (Some(svc), Some(start)) = (c.device["service"].as_str(), c.device["start"].as_i64()) else {
        return Skipped("No driver service found for the WiFi device.".into());
    };
    if start != 4 {
        return Skipped("The WiFi driver service is not disabled.".into());
    }
    let id = match wifi_device_id(c) {
        Ok(i) => i,
        Err(e) => return e,
    };
    let key = format!(r"HKLM:\SYSTEM\CurrentControlSet\Services\{svc}");
    record!(j, "enable_driver_service", Undo::Ps { script: format!("Set-ItemProperty {} -Name Start -Value {start}", q(&key)) });
    // 3 = SERVICE_DEMAND_START, the normal value for PnP network drivers.
    if let Err(e) = ps_or_fail(&format!("Set-ItemProperty {} -Name Start -Value 3", q(&key)), "Re-enabling the WiFi driver") {
        return e;
    }
    match pnp_restart(&id) {
        Applied(_) if probes::device_info(c)["problem"] == 0 => Applied("Turned the WiFi driver back on.".into()),
        Failed(_) | Applied(_) => NeedsReboot("Turned the WiFi driver back on; it starts after a restart.".into()),
        other => other,
    }
}

fn restart_device(c: &mut Ctx, _: &mut Journal) -> FixOutcome {
    match wifi_device_id(c) {
        Ok(id) => pnp_restart(&id),
        Err(e) => e,
    }
}

fn rescan_devices(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let code = exe("pnputil.exe", &["/scan-devices"]);
    wait(5);
    if code != 0 {
        return Failed(format!("Hardware scan failed (code {code})."));
    }
    restore_profiles(c, j);
    Applied("Asked Windows to look for the WiFi hardware again.".into())
}

/// After the device came back with no profiles (removing a device deletes them), put back the copies
/// `backup_profiles` kept. Each restored profile is journaled so rollback deletes it again.
fn restore_profiles(c: &mut Ctx, j: &mut Journal) -> usize {
    c.refresh();
    let (Some(g), Ok(w)) = (c.wlan_guid(), Wlan::open()) else { return 0 };
    if !w.profiles(&g).unwrap_or_default().is_empty() {
        return 0;
    }
    let mut n = 0;
    for f in std::fs::read_dir(probes::profiles_dir()).into_iter().flatten().flatten() {
        let Ok(xml) = std::fs::read_to_string(f.path()) else { continue };
        let Some(name) = xml.split("<name>").nth(1).and_then(|s| s.split("</name>").next()) else { continue };
        let name = name.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&");
        if j.record("restore_profiles", Undo::WlanProfile { iface: wlan::guid_str(&g), name, xml: None }).is_ok() && w.set_profile(&g, &xml).is_ok() {
            n += 1;
        }
    }
    n
}

fn reinstall_driver(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let vault = crate::data_dir().join("drivers");
    let has_vault = std::fs::read_dir(&vault).is_ok_and(|mut d| d.next().is_some());
    let code = if has_vault {
        exe("pnputil.exe", &["/add-driver", &format!("{}\\*.inf", vault.display()), "/subdirs", "/install"])
    } else {
        // DriverStore fallback: newest stored INF that names this device's VEN&DEV.
        let hw = probes::strings(&c.device["hwids"]).into_iter().chain(c.state.wifi_hardware_ids.clone()).next().unwrap_or_default();
        let Some(vendev) = hw.split('\\').nth(1).and_then(|s| s.split("&SUBSYS").next()).map(str::to_string) else {
            return Failed("No saved driver and the WiFi hardware is unknown.".into());
        };
        let inf = ps_json(&format!(
            r"@{{f=(Get-ChildItem C:\Windows\System32\DriverStore\FileRepository -Filter *.inf -Recurse -EA SilentlyContinue | Select-String -SimpleMatch {} -List -EA SilentlyContinue | Sort-Object {{ (Get-Item $_.Path).LastWriteTime }} -Descending | select -First 1).Path}}",
            q(&vendev)
        ))
        .unwrap_or_default();
        let Some(inf) = inf["f"].as_str() else { return Failed("No WiFi driver found in the vault or driver store.".into()) };
        exe("pnputil.exe", &["/add-driver", inf, "/install"])
    };
    exe("pnputil.exe", &["/scan-devices"]);
    wait(8);
    // A rescan may bind Windows' older inbox driver; once the device is back, install the saved one onto it.
    let oem = |c: &Ctx| probes::device_info(c)["inf"].as_str().is_some_and(|i| i.to_ascii_lowercase().starts_with("oem"));
    if has_vault && code != 3010 && !oem(c) {
        exe("pnputil.exe", &["/add-driver", &format!("{}\\*.inf", vault.display()), "/subdirs", "/install"]);
        wait(8);
    }
    match code {
        3010 => NeedsReboot("Reinstalled the WiFi driver; it starts after a restart.".into()),
        // 259 = ERROR_NO_MORE_ITEMS: package already present, devices left as they were.
        0 | 259 => {
            let restored = restore_profiles(c, j);
            // Whole sentences, so each one translates as it is (i18n.rs).
            Applied(match (has_vault && !oem(c), restored) {
                (true, 0) => "WiFi works again with an older built-in Windows driver.".into(),
                (true, n) => format!("WiFi works again with an older built-in Windows driver, and {n} saved WiFi networks were put back."),
                (false, 0) => "Reinstalled the WiFi driver.".into(),
                (false, n) => format!("Reinstalled the WiFi driver and put back {n} saved WiFi networks."),
            })
        }
        _ => Failed(format!("Driver install failed (code {code}).")),
    }
}

fn enable_adapter(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let name = match c.wifi() {
        Ok(a) => a.name.clone(),
        Err(e) => return Failed(e),
    };
    record!(j, "enable_adapter", Undo::Ps { script: format!("Disable-NetAdapter -Name {} -Confirm:$false", q(&name)) });
    if let Err(e) = ps_or_fail(&format!("Enable-NetAdapter -Name {} -Confirm:$false", q(&name)), "Enabling the WiFi adapter") {
        return e;
    }
    wait(5);
    Applied("Turned the WiFi adapter back on.".into())
}

fn radio_on(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let Some(g) = c.wlan_guid() else { return Failed("WiFi adapter not found.".into()) };
    record!(j, "radio_on", Undo::Radio { iface: wlan::guid_str(&g), on: false });
    match Wlan::open().and_then(|w| w.set_radio(&g, true)) {
        Ok(()) => {
            wait(3);
            Applied("Switched WiFi back on.".into())
        }
        Err(e) => Failed(format!("Could not switch WiFi on (error {e}).")),
    }
}

/// Connects and waits; Err(Some(reason)) if Windows logged a failure reason.
fn connect_and_wait(w: &Wlan, g: &windows::core::GUID, profile: &str) -> Result<(), Option<u32>> {
    w.connect(g, profile).map_err(|_| None)?;
    for _ in 0..25 {
        wait(1);
        if w.is_connected(g) {
            return Ok(());
        }
    }
    Err(probes::last_connect_failure(2).map(|(_, r)| r))
}

fn set_autoconnect(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let Some(g) = c.wlan_guid() else { return Failed("WiFi adapter not found.".into()) };
    let Ok(w) = Wlan::open() else { return Failed("WiFi service unavailable.".into()) };
    let Some(net) = probes::nearby(&w, &g, false, c.state.last_ssid.as_deref()).map(|n| n.0).unwrap_or_default().into_iter().find(|n| Some(&n.ssid) == c.target.as_ref() && !n.profile.is_empty()) else {
        return Failed("The saved network is not nearby any more.".into());
    };
    let Ok(old) = w.profile_xml(&g, &net.profile) else { return Failed("Could not read the saved network.".into()) };
    record!(j, "set_autoconnect", Undo::WlanProfile { iface: wlan::guid_str(&g), name: net.profile.clone(), xml: Some(old.clone()) });
    let new = old.replace("<connectionMode>manual</connectionMode>", "<connectionMode>auto</connectionMode>");
    if let Err((e, r)) = w.set_profile(&g, &new) {
        return Failed(format!("Could not update the saved network (error {e}, reason {r})."));
    }
    match connect_and_wait(&w, &g, &net.profile) {
        Ok(()) => Applied(format!("Set \"{}\" to connect automatically and connected.", net.ssid)),
        Err(_) => Applied(format!("Set \"{}\" to connect automatically.", net.ssid)),
    }
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&apos;")
}

/// WLAN profile XML for a nearby network. Validates the password (trust boundary: user input).
pub fn profile_xml(name: &str, net: &wlan::Net, password: Option<&str>) -> Result<String, String> {
    use windows::Win32::NetworkManagement::WiFi::*;
    let hex: String = net.ssid.bytes().map(|b| format!("{b:02X}")).collect();
    let security = if !net.secured {
        "<authEncryption><authentication>open</authentication><encryption>none</encryption><useOneX>false</useOneX></authEncryption>".to_string()
    } else {
        let pw = password.ok_or("password needed")?;
        let is_hex_key = pw.len() == 64 && pw.chars().all(|c| c.is_ascii_hexdigit());
        if !is_hex_key && !(8..=63).contains(&pw.len()) {
            return Err("A WiFi password is 8 to 63 characters long.".into());
        }
        if pw.chars().any(|c| !(' '..='~').contains(&c)) {
            return Err("A WiFi password can only use letters, digits and symbols.".into());
        }
        let auth = match DOT11_AUTH_ALGORITHM(net.auth) {
            DOT11_AUTH_ALGO_WPA3_SAE => "WPA3SAE",
            DOT11_AUTH_ALGO_WPA_PSK => "WPAPSK",
            DOT11_AUTH_ALGO_RSNA_PSK => "WPA2PSK",
            _ => return Err("This network uses a sign-in method Autoheal can't set up (enterprise or legacy).".into()),
        };
        let enc = if DOT11_CIPHER_ALGORITHM(net.cipher) == DOT11_CIPHER_ALGO_TKIP { "TKIP" } else { "AES" };
        format!(
            "<authEncryption><authentication>{auth}</authentication><encryption>{enc}</encryption><useOneX>false</useOneX></authEncryption><sharedKey><keyType>{}</keyType><protected>false</protected><keyMaterial>{}</keyMaterial></sharedKey>",
            if is_hex_key { "networkKey" } else { "passPhrase" },
            xml_escape(pw)
        )
    };
    Ok(format!(
        r#"<?xml version="1.0"?><WLANProfile xmlns="http://www.microsoft.com/networking/WLAN/profile/v1"><name>{n}</name><SSIDConfig><SSID><hex>{hex}</hex><name>{s}</name></SSID></SSIDConfig><connectionType>ESS</connectionType><connectionMode>auto</connectionMode><MSM><security>{security}</security></MSM></WLANProfile>"#,
        n = xml_escape(name),
        s = xml_escape(&net.ssid)
    ))
}

fn connect_wifi(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let Some(g) = c.wlan_guid() else { return Failed("WiFi adapter not found.".into()) };
    let Ok(w) = Wlan::open() else { return Failed("WiFi service unavailable.".into()) };
    let Some(ssid) = c.answers.get("ssid").cloned().or_else(|| c.target.clone()) else {
        return Skipped("None of the WiFi networks this computer knows is nearby.".into());
    };
    let (nets, blind) = probes::nearby(&w, &g, false, c.state.last_ssid.as_deref()).unwrap_or_default();
    // Blind (location gate): no profile for it either, so assume a WPA2-PSK network and let the attempt decide.
    let guess = blind.then(|| wlan::Net { ssid: ssid.clone(), profile: String::new(), signal: 0, secured: true, auth: 7, cipher: 4, connected: false });
    let Some(net) = nets.iter().find(|n| n.ssid == ssid && !n.profile.is_empty()).or_else(|| nets.iter().find(|n| n.ssid == ssid)).cloned().or(guess) else {
        return Failed(format!("The WiFi network \"{ssid}\" is not in range."));
    };
    let ask = |prompt: String| NeedsUser(crate::NeedsUser { router: None, kind: "wifi_password".into(), options: vec![], ssid: Some(ssid.clone()), query: None, prompt });
    let first_ask = format!("Type the WiFi password for \"{ssid}\". It is often printed on a sticker on the router.");
    let password = c.answers.get("wifi_password").cloned();

    if password.is_none() && net.secured {
        if net.profile.is_empty() || c.auth_failed {
            return ask(first_ask);
        }
        // A saved profile exists and hasn't failed recently: just try it.
        return match connect_and_wait(&w, &g, &net.profile) {
            Ok(()) => Applied(format!("Connected to \"{ssid}\".")),
            Err(Some(r)) if wlan::is_auth_failure(r) => ask(first_ask),
            Err(_) => Failed(format!("Could not connect to \"{ssid}\".")),
        };
    }
    let name = if net.profile.is_empty() { ssid.clone() } else { net.profile.clone() };
    let xml = match profile_xml(&name, &net, password.as_deref()) {
        Ok(x) => x,
        Err(msg) => return ask(format!("{msg} Type the WiFi password for \"{ssid}\" again.")),
    };
    let old = w.profile_xml(&g, &name).ok();
    record!(j, "connect_wifi", Undo::WlanProfile { iface: wlan::guid_str(&g), name: name.clone(), xml: old });
    if let Err((e, r)) = w.set_profile(&g, &xml) {
        return Failed(format!("Windows did not accept the WiFi settings (error {e}, reason {r})."));
    }
    match connect_and_wait(&w, &g, &name) {
        Ok(()) => Applied(format!("Saved the password for \"{ssid}\" and connected.")),
        Err(Some(r)) if wlan::is_auth_failure(r) => ask(format!("That password did not work for \"{ssid}\". Please check it and type it again.")),
        Err(_) => Failed(format!("Saved the password but could not connect to \"{ssid}\".")),
    }
}

fn enable_ipv4(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let name = match c.wifi() {
        Ok(a) => a.name.clone(),
        Err(e) => return Failed(e),
    };
    record!(j, "enable_ipv4", Undo::Ps { script: format!("Disable-NetAdapterBinding -Name {} -ComponentID ms_tcpip", q(&name)) });
    if let Err(e) = ps_or_fail(&format!("Enable-NetAdapterBinding -Name {} -ComponentID ms_tcpip", q(&name)), "Enabling IPv4") {
        return e;
    }
    wait(3);
    Applied("Turned Internet Protocol v4 back on for WiFi.".into())
}

fn use_dhcp(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let a = match c.wifi() {
        Ok(a) => a.clone(),
        Err(e) => return Failed(e),
    };
    let i = a.if_index;
    let v = probes::ip_info(&a);
    let gw = ps_items(&v["gw"]).first().and_then(Value::as_str).map(str::to_string);
    let mut undo = format!("Set-NetIPInterface -InterfaceIndex {i} -Dhcp Disabled\nGet-NetIPAddress -InterfaceIndex {i} -AddressFamily IPv4 -EA SilentlyContinue | Remove-NetIPAddress -Confirm:$false -EA SilentlyContinue");
    for (n, x) in ps_items(&v["addrs"]).iter().filter(|x| x["origin"] == "Manual").enumerate() {
        let gwarg = match (&gw, n) {
            (Some(g), 0) => format!(" -DefaultGateway {}", q(g)),
            _ => String::new(),
        };
        undo.push_str(&format!(
            "\nNew-NetIPAddress -InterfaceIndex {i} -IPAddress {} -PrefixLength {}{gwarg} | Out-Null",
            q(x["ip"].as_str().unwrap_or("")),
            x["len"].as_u64().unwrap_or(24)
        ));
    }
    record!(j, "use_dhcp", Undo::Ps { script: undo });
    let apply = format!(
        "Remove-NetRoute -InterfaceIndex {i} -DestinationPrefix 0.0.0.0/0 -Confirm:$false -EA SilentlyContinue\nGet-NetIPAddress -InterfaceIndex {i} -AddressFamily IPv4 -EA SilentlyContinue | Remove-NetIPAddress -Confirm:$false -EA SilentlyContinue\nSet-NetIPInterface -InterfaceIndex {i} -Dhcp Enabled"
    );
    if let Err(e) = ps_or_fail(&apply, "Switching to automatic address") {
        return e;
    }
    wait(5);
    Applied("Switched WiFi from a wrong fixed address to an automatic one.".into())
}

fn renew_dhcp(c: &mut Ctx, _: &mut Journal) -> FixOutcome {
    let name = match c.wifi() {
        Ok(a) => a.name.clone(),
        Err(e) => return Failed(e),
    };
    match exe("ipconfig.exe", &["/renew", &name]) {
        0 => Applied("Asked the router for a new address.".into()),
        code => Failed(format!("The router did not give an address (code {code}).")),
    }
}

fn remove_bad_routes(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let Ok(a) = c.wifi() else { return Failed("WiFi adapter not found.".into()) };
    let routes: Vec<Value> = c.bad.as_array().cloned().unwrap_or_default().into_iter().filter(|r| r["idx"] == a.if_index).collect();
    if routes.is_empty() {
        return Skipped("No bad routes on WiFi.".into());
    }
    let arg = |r: &Value, k: &str| q(r[k].as_str().unwrap_or(""));
    // A hijack pins its dead hop with a static neighbor entry (else Windows skips the route); remove it too.
    let pinned: Vec<&Value> = routes.iter().filter(|r| r["mac"].is_string()).collect();
    let undo = routes
        .iter()
        .map(|r| format!("New-NetRoute -DestinationPrefix {} -InterfaceIndex {} -NextHop {} -RouteMetric {} -EA SilentlyContinue | Out-Null", arg(r, "prefix"), r["idx"], arg(r, "hop"), r["metric"]))
        .chain(pinned.iter().map(|r| format!("New-NetNeighbor -InterfaceIndex {} -IPAddress {} -LinkLayerAddress {} -PolicyStore ActiveStore -EA SilentlyContinue | Out-Null", r["idx"], arg(r, "hop"), arg(r, "mac"))))
        .collect::<Vec<_>>()
        .join("\n");
    record!(j, "remove_bad_routes", Undo::Ps { script: undo });
    let apply = routes
        .iter()
        .map(|r| format!("Remove-NetRoute -DestinationPrefix {} -InterfaceIndex {} -NextHop {} -Confirm:$false", arg(r, "prefix"), r["idx"], arg(r, "hop")))
        .chain(pinned.iter().map(|r| format!("Remove-NetNeighbor -InterfaceIndex {} -IPAddress {} -Confirm:$false -EA SilentlyContinue", r["idx"], arg(r, "hop"))))
        .collect::<Vec<_>>()
        .join("\n");
    match ps_or_fail(&apply, "Removing routes") {
        Ok(()) => Applied("Removed network routes that sent internet traffic to a dead end.".into()),
        Err(e) => e,
    }
}

fn disable_block_rules(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let names: Vec<String> = c.bad.as_array().into_iter().flatten().filter_map(|r| r["name"].as_str().map(q)).collect();
    if names.is_empty() {
        return Skipped("No blocking firewall rules.".into());
    }
    let list = names.join(",");
    record!(j, "disable_block_rules", Undo::Ps { script: format!("Enable-NetFirewallRule -Name {list}") });
    match ps_or_fail(&format!("Disable-NetFirewallRule -Name {list}"), "Disabling firewall rules") {
        Ok(()) => Applied("Turned off a firewall rule that blocked the internet on WiFi.".into()),
        Err(e) => e,
    }
}

/// Static DNS servers on the Wi-Fi interface (empty = automatic from DHCP).
pub(super) fn static_dns(a: &super::Adapter) -> Vec<String> {
    let v = ps_json(&format!(
        r"@{{v=(Get-ItemProperty 'HKLM:\SYSTEM\CurrentControlSet\Services\Tcpip\Parameters\Interfaces\{{{}}}' -EA SilentlyContinue).NameServer}}",
        a.guid.trim_matches(|c| c == '{' || c == '}')
    ))
    .unwrap_or_default();
    v["v"].as_str().unwrap_or("").split([',', ' ']).filter(|s| !s.is_empty()).map(String::from).collect()
}

fn dns_undo(i: u32, old: &[String]) -> String {
    if old.is_empty() {
        format!("Set-DnsClientServerAddress -InterfaceIndex {i} -ResetServerAddresses")
    } else {
        format!("Set-DnsClientServerAddress -InterfaceIndex {i} -ServerAddresses @({})", old.iter().map(|s| q(s)).collect::<Vec<_>>().join(","))
    }
}

fn reset_dns(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let a = match c.wifi() {
        Ok(a) => a.clone(),
        Err(e) => return Failed(e),
    };
    let old = static_dns(&a);
    if old.is_empty() {
        return Skipped("DNS is already automatic.".into());
    }
    record!(j, "reset_dns", Undo::Ps { script: dns_undo(a.if_index, &old) });
    match ps_or_fail(&format!("Set-DnsClientServerAddress -InterfaceIndex {} -ResetServerAddresses; Clear-DnsClientCache", a.if_index), "Resetting DNS") {
        Ok(()) => Applied("Set website name lookup (DNS) back to automatic.".into()),
        Err(e) => e,
    }
}

fn use_public_dns(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let a = match c.wifi() {
        Ok(a) => a.clone(),
        Err(e) => return Failed(e),
    };
    record!(j, "use_public_dns", Undo::Ps { script: dns_undo(a.if_index, &static_dns(&a)) });
    match ps_or_fail(&format!("Set-DnsClientServerAddress -InterfaceIndex {} -ServerAddresses @('1.1.1.1','8.8.8.8'); Clear-DnsClientCache", a.if_index), "Setting DNS") {
        Ok(()) => Applied("Switched website name lookup (DNS) to reliable public servers.".into()),
        Err(e) => e,
    }
}

fn disable_proxy(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let users: Vec<Value> = c.bad.as_array().cloned().unwrap_or_default();
    if users.is_empty() {
        return Skipped("No broken proxy.".into());
    }
    let (mut undo, mut apply) = (vec![], vec![]);
    for u in &users {
        let sid = u["sid"].as_str().unwrap_or("");
        let key = q(&format!(r"Registry::HKEY_USERS\{sid}\Software\Microsoft\Windows\CurrentVersion\Internet Settings"));
        let conn = q(&format!(r"Registry::HKEY_USERS\{sid}\Software\Microsoft\Windows\CurrentVersion\Internet Settings\Connections"));
        // The DefaultConnectionSettings blob mirrors the UI; byte 8 flags: 2 = proxy, 4 = PAC URL.
        let blob = ps_json(&format!("@{{b=$(try {{ [Convert]::ToBase64String((Get-ItemProperty {conn}).DefaultConnectionSettings) }} catch {{ $null }})}}")).unwrap_or_default();
        undo.push(format!("Set-ItemProperty {key} -Name ProxyEnable -Value {} -Type DWord", u["enable"].as_i64().unwrap_or(0)));
        if let Some(pac) = u["pac"].as_str() {
            undo.push(format!("Set-ItemProperty {key} -Name AutoConfigURL -Value {}", q(pac)));
        }
        if let Some(b) = blob["b"].as_str() {
            undo.push(format!("Set-ItemProperty {conn} -Name DefaultConnectionSettings -Value ([Convert]::FromBase64String({})) -Type Binary", q(b)));
            apply.push(format!("$b = (Get-ItemProperty {conn}).DefaultConnectionSettings; if ($b.Length -gt 8) {{ $b[8] = $b[8] -band 0xF9; Set-ItemProperty {conn} -Name DefaultConnectionSettings -Value $b -Type Binary }}"));
        }
        apply.push(format!("Set-ItemProperty {key} -Name ProxyEnable -Value 0 -Type DWord"));
        if u["pac"].is_string() {
            apply.push(format!("Remove-ItemProperty {key} -Name AutoConfigURL -EA SilentlyContinue"));
        }
    }
    record!(j, "disable_proxy", Undo::Ps { script: undo.join("\n") });
    match ps_or_fail(&apply.join("\n"), "Turning off the proxy") {
        Ok(()) => Applied("Turned off a broken proxy setting that stopped web pages loading.".into()),
        Err(e) => e,
    }
}

fn clean_hosts(_: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let Ok(text) = std::fs::read_to_string(HOSTS) else { return Failed("Could not read the hosts file.".into()) };
    let dir = crate::data_dir().join("backup");
    let backup = dir.join(format!("hosts-{}.bak", crate::file_id(&j.run_id)));
    if std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(&backup, &text)).is_err() {
        return Failed("Could not back up the hosts file, so it was left alone.".into());
    }
    record!(j, "clean_hosts", Undo::File { path: HOSTS.into(), backup: backup.to_string_lossy().into() });
    let cleaned: Vec<String> = text.lines().map(|l| if probes::hijacked_line(l) { format!("# [autoheal disabled] {l}") } else { l.to_string() }).collect();
    if let Err(e) = std::fs::write(HOSTS, cleaned.join("\r\n") + "\r\n") {
        return Failed(format!("Could not update the hosts file: {e}"));
    }
    let _ = ps("Clear-DnsClientCache");
    Applied(format!("Removed hosts file entries that redirected important websites (backup: {}).", backup.display()))
}
