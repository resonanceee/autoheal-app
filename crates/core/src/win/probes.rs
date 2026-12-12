//! Probes, in layer order. Each returns findings; the first failing finding
//! with a rule stops the walk. Ids here are the `id`s in rules/internet.toml.

use super::net;
use super::wlan::{self, Wlan};
use super::{Ctx, ps_json, q};
use crate::engine::Probe;
use crate::winlogic::ps_items;
use crate::{Finding, Layer, router};
pub use crate::net::{PROBE_HOST, hijacked_line, proxy_targets, same_subnet, url_hostport};
use serde_json::{Value, json};
use std::net::{Ipv4Addr, SocketAddrV4, ToSocketAddrs};
use std::time::Duration;

pub const PROBES: &[Probe<Ctx>] = &[
    Probe { name: "location_consent", description: "Checking Windows Location (Windows 11 needs it for WiFi)", run: location },
    Probe { name: "wlan_service", description: "Checking the WiFi service", run: wlan_service },
    Probe { name: "wifi_device", description: "Checking the WiFi hardware and driver", run: wifi_device },
    Probe { name: "wifi_adapter", description: "Checking the WiFi adapter is switched on", run: adapter },
    Probe { name: "wifi_radio", description: "Checking the WiFi radio and airplane mode", run: radio },
    Probe { name: "wifi_connection", description: "Checking saved and nearby WiFi networks", run: connection },
    Probe { name: "ip_config", description: "Checking the network address", run: ip_config },
    Probe { name: "gateway", description: "Checking the router answers", run: gateway },
    Probe { name: "routes", description: "Checking network routes", run: routes },
    Probe { name: "firewall", description: "Checking the firewall", run: firewall },
    Probe { name: "dns", description: "Checking website name lookup", run: dns },
    Probe { name: "proxy", description: "Checking proxy settings", run: proxy },
    Probe { name: "hosts_file", description: "Checking the hosts file", run: hosts },
    Probe { name: "internet", description: "Checking the internet", run: internet },
    Probe { name: "speed", description: "Measuring the internet speed", run: speed },
    Probe { name: "router", description: "Checking the router and the WiFi signal", run: router_probe },
];

const LOCATION_KEY: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\location";

pub fn strings(v: &Value) -> Vec<String> {
    match v {
        Value::Array(a) => a.iter().filter_map(|x| x.as_str().map(String::from)).collect(),
        Value::String(s) => vec![s.clone()],
        _ => vec![],
    }
}

fn ip_of(v: &Value) -> Option<Ipv4Addr> {
    v.as_str()?.parse().ok()
}

fn location(c: &mut Ctx) -> Vec<Finding> {
    c.refresh();
    let machine = ps_json(&format!("@{{v=(Get-ItemProperty 'HKLM:\\{LOCATION_KEY}' -EA SilentlyContinue).Value}}"))
        .map(|v| v["v"].as_str().unwrap_or("").to_string())
        .unwrap_or_default();
    // Only the API answer counts: consent lives in camsvc's database (registry may disagree), and WlanSvc
    // keeps the consent it saw at its start, so even "Location on" can still deny until WlanSvc restarts;
    // enable_location handles both. No API answer = service/adapter down: those probes flag it.
    let w = Wlan::open().ok();
    let api = c.wlan_guid().and_then(|g| Some(w.as_ref()?.networks(&g).err()));
    // With Location off only scanning and listing are blocked; a connected PC is online, and Location may be off on
    // purpose (a privacy setting): no fault (tester, Windows 0.5.0: switched on, WlanSvc restarted, for "open WhatsApp").
    let connected = c.wlan_guid().is_some_and(|g| w.as_ref().is_some_and(|w| w.is_connected(&g)));
    let ev = json!({"machine_consent_registry": machine, "wlan_api_checked": api.is_some(), "wlan_api_error": api.flatten(), "connected": connected});
    if api == Some(Some(wlan::ACCESS_DENIED)) && !connected {
        vec![Finding::bad("wlan.location_off", Layer::Local, "Location is off, so Windows blocks WiFi.", ev)]
    } else if api == Some(Some(wlan::ACCESS_DENIED)) {
        vec![Finding::ok("wlan.location", Layer::Local, "WiFi works with Location off.", ev)]
    } else {
        vec![Finding::ok("wlan.location", Layer::Local, "Location is allowed.", ev)]
    }
}

fn wlan_service(_: &mut Ctx) -> Vec<Finding> {
    let v = ps_json("Get-Service WlanSvc | % { @{status=$_.Status.ToString(); start=$_.StartType.ToString()} }").unwrap_or_default();
    if v["status"] == "Running" {
        vec![Finding::ok("wlan.service", Layer::Local, "The WiFi service is running.", v)]
    } else {
        vec![Finding::bad("wlan.service_stopped", Layer::Local, "The WiFi service is not running.", v)]
    }
}

/// PnP view of the Wi-Fi device: by adapter, remembered instance id, or PCI class 0280 (wireless).
pub fn device_info(c: &Ctx) -> Value {
    let id = c.wifi.as_ref().map(|a| a.pnp_id.clone()).or_else(|| c.state.wifi_instance_id.clone()).unwrap_or_default();
    ps_json(&format!(
        r#"$d = $null; if ({id}) {{ $d = Get-PnpDevice -InstanceId {id} -EA SilentlyContinue }}
if (-not $d) {{ $d = Get-PnpDevice -EA SilentlyContinue | ? {{ $_.HardwareID -match 'CC_0280' }} | select -First 1 }}
if (-not $d) {{ @{{found=$false}} }} else {{
$p = @{{}}; Get-PnpDeviceProperty -InstanceId $d.InstanceId -KeyName DEVPKEY_Device_Service,DEVPKEY_Device_DriverInfPath -EA SilentlyContinue | % {{ $p[$_.KeyName] = $_.Data }}
$svc = $p['DEVPKEY_Device_Service']; $start = $null
if ($svc) {{ $start = (Get-ItemProperty "HKLM:\SYSTEM\CurrentControlSet\Services\$svc" -EA SilentlyContinue).Start }}
@{{found=$true; id=$d.InstanceId; present=$d.Present; problem=[int]$d.Problem; status=$d.Status; service=$svc; start=$start; inf=$p['DEVPKEY_Device_DriverInfPath']; hwids=@($d.HardwareID); name=$d.FriendlyName}} }}"#,
        id = q(&id)
    ))
    .unwrap_or_default()
}

fn wifi_device(c: &mut Ctx) -> Vec<Finding> {
    let d = device_info(c);
    c.device = d.clone();
    let l = Layer::Local;
    if d["found"] != true || d["present"] == false {
        return vec![Finding::bad("device.missing", l, "Windows can't see the WiFi hardware.", d)];
    }
    let problem = d["problem"].as_i64().unwrap_or(0);
    // CM_PROB_DISABLED 22, CM_PROB_FAILED_INSTALL 28; service Start=4 means SERVICE_DISABLED.
    let f = match problem {
        22 => Finding::bad("device.disabled", l, "The WiFi hardware is switched off in Device Manager.", d),
        28 | 1 | 18 => Finding::bad("device.no_driver", l, "The WiFi driver is missing.", d),
        0 if d["start"] == 4 => Finding::bad("device.driver_error", l, "The WiFi driver is turned off.", d),
        0 => {
            if let Some(id) = d["id"].as_str() {
                c.state.wifi_instance_id = Some(id.into());
                c.state.wifi_hardware_ids = strings(&d["hwids"]);
                c.state.save();
            }
            Finding::ok("device.ok", l, "The WiFi hardware is working.", d)
        }
        _ => Finding::bad("device.driver_error", l, "The WiFi driver has a problem.", d),
    };
    vec![f]
}

fn adapter(c: &mut Ctx) -> Vec<Finding> {
    let l = Layer::Local;
    match &c.wifi {
        None => vec![Finding::bad("adapter.missing", l, "The WiFi adapter is not showing up in Windows.", json!({"iface": c.iface}))],
        Some(a) if !a.admin_up => vec![Finding::bad("adapter.disabled", l, "The WiFi adapter is turned off.", json!({"name": a.name}))],
        Some(a) => vec![Finding::ok("adapter.enabled", l, "The WiFi adapter is on.", json!({"name": a.name}))],
    }
}

/// `{v}`: 1 while airplane mode is on.
pub const AIRPLANE: &str = r"@{v=(Get-ItemProperty 'HKLM:\SYSTEM\CurrentControlSet\Control\RadioManagement\SystemRadioState' -EA SilentlyContinue).'(default)'}";

pub fn airplane_on() -> bool {
    ps_json(AIRPLANE).map(|v| v["v"] == 1).unwrap_or(false)
}

fn radio(c: &mut Ctx) -> Vec<Finding> {
    let l = Layer::Local;
    let Some(g) = c.wlan_guid() else { return vec![] };
    let phys = Wlan::open().and_then(|w| w.radio(&g)).unwrap_or_default();
    let airplane = airplane_on();
    let ev = json!({"phys_sw_hw": phys, "airplane": airplane});
    let sw_off = phys.iter().any(|p| !p.0);
    let hw_off = phys.iter().any(|p| !p.1);
    // Airplane mode with WiFi re-enabled is a legit state (WiFi on a plane); only flag it if WiFi is off.
    if airplane && (sw_off || hw_off) {
        vec![Finding::bad("wlan.airplane_mode", l, "Airplane mode is on.", ev)]
    } else if hw_off {
        vec![Finding::bad("wlan.radio_hw_off", l, "WiFi is switched off with a key or switch on the computer.", ev)]
    } else if sw_off {
        vec![Finding::bad("wlan.radio_off", l, "WiFi is switched off.", ev)]
    } else {
        vec![Finding::ok("wlan.radio_on", l, "WiFi is switched on.", ev)]
    }
}

/// (ssid, reason) of connection failures logged since the last successful connect (8001) within
/// `minutes`, preferring an authentication reason. A wrong key shows up as "security stopped" (11004)
/// with SecurityHintCode MSMSEC_PSK_MISMATCH_SUSPECTED, while the final 8002 often just says
/// "cancelled" or "network not available".
pub fn last_connect_failure(minutes: u32) -> Option<(String, u32)> {
    let v = ps_json(&format!(
        r#"$r=@(); foreach ($e in Get-WinEvent -FilterHashtable @{{LogName='Microsoft-Windows-WLAN-AutoConfig/Operational';Id=8001,8002,11004;StartTime=(Get-Date).AddMinutes(-{minutes})}} -EA SilentlyContinue) {{
  if ($e.Id -eq 8001) {{ break }}
  $h=@{{}}; ([xml]$e.ToXml()).Event.EventData.Data | % {{ $h[$_.Name] = $_.'#text' }}
  $c = if ($e.Id -eq 11004) {{ $h['SecurityHintCode'] }} else {{ $h['ReasonCode'] }}
  if ($c -and $c -ne '0') {{ $r += @{{ssid=$h['SSID']; code=[uint32]$c}} }} }}
@{{r=$r}}"#
    ))
    .ok()?;
    let all: Vec<(String, u32)> = crate::winlogic::ps_items(&v["r"])
        .iter()
        .filter_map(|x| Some((x["ssid"].as_str().unwrap_or("").to_string(), x["code"].as_u64()? as u32)))
        .collect();
    all.iter().find(|(_, c)| wlan::is_auth_failure(*c)).or(all.first()).cloned()
}

pub fn profiles_dir() -> std::path::PathBuf {
    crate::data_dir().join("profiles")
}

/// Keeps a copy of every saved WiFi profile (keys stay DPAPI-encrypted) while things work, because
/// removing the WiFi device deletes its profiles along with it.
fn backup_profiles(w: &Wlan, g: &windows::core::GUID) {
    let dir = profiles_dir();
    let _ = std::fs::create_dir_all(&dir);
    for name in w.profiles(g).unwrap_or_default() {
        if let Ok(xml) = w.profile_xml(g, &name) {
            let file: String = name.bytes().map(|b| format!("{b:02x}")).collect();
            let _ = std::fs::write(dir.join(format!("{file}.xml")), xml);
        }
    }
}

/// SSIDs this PC was connected to before (survives deleting the WLAN profile).
fn known_networks() -> Vec<String> {
    ps_json(r"@{n=@(Get-ChildItem 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\NetworkList\Profiles' -EA SilentlyContinue | % { Get-ItemProperty $_.PSPath } | ? { $_.NameType -eq 71 } | % { $_.ProfileName })}")
        .map(|v| strings(&v["n"]))
        .unwrap_or_default()
}

/// Nearby networks, strongest first, plus `blind` = the location gate denied the list. Blind, every
/// saved profile is assumed nearby (last-used first, WPA2-PSK assumed) and connection attempts tell the rest.
pub fn nearby(w: &Wlan, g: &windows::core::GUID, fresh_scan: bool, last: Option<&str>) -> Result<(Vec<wlan::Net>, bool), u32> {
    let listed = if fresh_scan {
        w.scan(g).and_then(|()| {
            std::thread::sleep(Duration::from_secs(4)); // WlanScan docs: drivers finish within 4s
            w.networks(g)
        })
    } else {
        w.networks(g)
    };
    match listed {
        Ok(mut v) => {
            v.sort_by(|a, b| b.signal.cmp(&a.signal));
            Ok((v, false))
        }
        Err(wlan::ACCESS_DENIED) => {
            let mut p = w.profiles(g)?;
            p.sort_by_key(|n| Some(n.as_str()) != last);
            let guess = |n: String| wlan::Net { ssid: n.clone(), profile: n, signal: 0, secured: true, auth: 7, cipher: 4, connected: false };
            Ok((p.into_iter().map(guess).collect(), true))
        }
        Err(e) => Err(e),
    }
}

fn connection(c: &mut Ctx) -> Vec<Finding> {
    let l = Layer::Association;
    let Some(g) = c.wlan_guid() else { return vec![] };
    let Ok(w) = Wlan::open() else { return vec![] };
    if w.is_connected(&g) {
        let ssid = w.networks(&g).ok().and_then(|n| n.into_iter().find(|n| n.connected)).map(|n| n.ssid);
        if ssid.is_some() && ssid != c.state.last_ssid {
            c.state.last_ssid = ssid.clone();
            c.state.save();
        }
        backup_profiles(&w, &g);
        return vec![Finding::ok("wlan.connected", l, "Connected to WiFi.", json!({"ssid": ssid}))];
    }
    let (nets, blind) = match nearby(&w, &g, true, c.state.last_ssid.as_deref()) {
        Ok(n) => n,
        Err(e) => return vec![Finding::bad("wlan.scan_failed", l, "Windows could not look for WiFi networks.", json!({"error": e}))],
    };
    let profiles = w.profiles(&g).unwrap_or_default();
    let in_range: Vec<&str> = if blind { vec![] } else { nets.iter().map(|n| n.ssid.as_str()).collect() };
    let mut ev = json!({"profiles": profiles, "in_range": in_range, "scan_blocked": blind});

    // Saved networks that are nearby, strongest first.
    if let Some(n) = nets.iter().find(|n| !n.profile.is_empty()) {
        c.target = Some(n.ssid.clone());
        ev["ssid"] = json!(n.ssid);
        let xml = w.profile_xml(&g, &n.profile).unwrap_or_default();
        if xml.contains("<connectionMode>manual</connectionMode>") {
            return vec![Finding::bad("wlan.autoconnect_off", l, &format!("WiFi is set not to join \"{}\" automatically.", n.ssid), ev)];
        }
        if let Some((ssid, reason)) = last_connect_failure(15) {
            ev["last_failure_reason"] = json!(reason);
            if wlan::is_auth_failure(reason) && (ssid == n.ssid || ssid == n.profile) {
                c.auth_failed = true;
                return vec![Finding::bad("wlan.auth_failed", l, &format!("The saved password for \"{}\" is not accepted.", n.ssid), ev)];
            }
        }
        let line = format!("Not connected to \"{}\" even though it is nearby.", n.ssid);
        // A phone's hotspot is no router: the phone's own settings instead (issue #27).
        if crate::net::phone_hotspot(&n.ssid).is_some() {
            return vec![Finding::bad("wlan.hotspot_not_connected", l, &line, ev)];
        }
        return vec![Finding::bad("wlan.not_connected", l, &line, ev)];
    }

    // Nothing saved is nearby. A network used before may be: its saved settings were lost (profile_missing,
    // or only a stale profile left). Asking for its password is the fix; otherwise it's out of range.
    let known = known_networks();
    let was_known = |s: &str| c.state.last_ssid.as_deref() == Some(s) || known.iter().any(|k| k == s || k.starts_with(&format!("{s} ")));
    c.target = nets.iter().find(|n| was_known(&n.ssid)).map(|n| n.ssid.clone());
    ev["target"] = json!(c.target);
    if let Some(t) = &c.target {
        vec![Finding::bad("wlan.no_profile", l, &format!("The saved settings for your WiFi \"{t}\" are missing."), ev)]
    } else if !profiles.is_empty() {
        vec![Finding::bad("wlan.ssid_absent", l, "The WiFi network this computer knows is not in range.", ev)]
    } else {
        c.target = nets.iter().find(|n| n.secured).map(|n| n.ssid.clone());
        vec![Finding::bad("wlan.no_profile", l, "This computer has no saved WiFi network.", ev)]
    }
}

pub fn ip_info(a: &super::Adapter) -> Value {
    let (if_index, name) = (a.if_index, q(&a.name));
    ps_json(&format!(
        r#"$b = (Get-NetAdapterBinding -Name {name} -ComponentID ms_tcpip -EA SilentlyContinue).Enabled
$i = Get-NetIPInterface -InterfaceIndex {if_index} -AddressFamily IPv4 -EA SilentlyContinue
@{{bound=$b; dhcp=$(if ($i) {{ $i.Dhcp.ToString() }}); addrs=@(Get-NetIPAddress -InterfaceIndex {if_index} -AddressFamily IPv4 -EA SilentlyContinue | % {{ @{{ip=$_.IPAddress; len=[int]$_.PrefixLength; origin=$_.PrefixOrigin.ToString()}} }}); gw=@(Get-NetRoute -InterfaceIndex {if_index} -DestinationPrefix 0.0.0.0/0 -EA SilentlyContinue | % {{ $_.NextHop }}); dns=@(Get-DnsClientServerAddress -InterfaceIndex {if_index} -AddressFamily IPv4 -EA SilentlyContinue | % {{ $_.ServerAddresses }})}}"#
    ))
    .unwrap_or_default()
}

fn ip_config(c: &mut Ctx) -> Vec<Finding> {
    let l = Layer::Ip;
    let Ok(a) = c.wifi().cloned() else { return vec![] };
    let mut v = ip_info(&a);
    if v["bound"] == false {
        return vec![Finding::bad("ip.ipv4_unbound", l, "Internet Protocol (IPv4) is switched off on WiFi.", v)];
    }
    let usable = |v: &Value| -> Option<(Ipv4Addr, u32)> {
        ps_items(&v["addrs"]).iter().find_map(|x| {
            let ip = ip_of(&x["ip"])?;
            (!ip.is_link_local()).then(|| (ip, x["len"].as_u64().unwrap_or(24) as u32))
        })
    };
    // DHCP may still be finishing right after a reconnect.
    for _ in 0..6 {
        if usable(&v).is_some() || v["dhcp"] != "Enabled" {
            break;
        }
        std::thread::sleep(Duration::from_secs(2));
        v = ip_info(&a);
    }
    let gw = ps_items(&v["gw"]).iter().find_map(ip_of).filter(|g| !g.is_unspecified());
    match (usable(&v), v["dhcp"] == "Enabled") {
        (None, true) => vec![Finding::bad("ip.dhcp_failed", l, "The router did not give this computer an address.", v)],
        (None, false) => vec![Finding::bad("ip.static_bad", l, "WiFi has a wrong fixed address.", v)],
        (Some((ip, len)), dhcp) => {
            c.ip = Some(ip);
            c.gateway = gw;
            let gw_ok = gw.is_some_and(|g| same_subnet(ip, g, len) && net::arp(g, ip));
            if !dhcp && !gw_ok {
                vec![Finding::bad("ip.static_bad", l, "WiFi has a wrong fixed address.", v)]
            } else {
                vec![Finding::ok("ip.ok", l, "This computer has a network address.", v)]
            }
        }
    }
}

fn gateway(c: &mut Ctx) -> Vec<Finding> {
    let l = Layer::Ip;
    let Some(ip) = c.ip else { return vec![] };
    match c.gateway {
        Some(g) if net::arp(g, ip) => {
            router::prefetch(move |t, p| crate::net::socket(t, p, Some(ip), None), g, net::mac(g, ip));
            vec![Finding::ok("ip.gateway", l, "The router answers.", json!({"gateway": g}))]
        }
        g => vec![Finding::bad("ip.gateway_unreachable", l, "The router does not answer.", json!({"gateway": g}))],
    }
}

fn routes(c: &mut Ctx) -> Vec<Finding> {
    let Ok(a) = c.wifi() else { return vec![] };
    // Prefixes /1../7 cover huge chunks of the internet: classic hijack (VPN-style split default).
    // 224.0.0.0/4 is the standard on-link multicast route every interface has.
    let v = ps_json(&format!(
        "@{{r=@(Get-NetRoute -AddressFamily IPv4 -InterfaceIndex {} -EA SilentlyContinue | ? {{ $l=[int]$_.DestinationPrefix.Split('/')[1]; $l -ge 1 -and $l -le 7 -and $_.DestinationPrefix -ne '224.0.0.0/4' }} | % {{ @{{prefix=$_.DestinationPrefix; hop=$_.NextHop; metric=[int]$_.RouteMetric; idx=[int]$_.InterfaceIndex; mac=(Get-NetNeighbor -InterfaceIndex $_.InterfaceIndex -IPAddress $_.NextHop -EA SilentlyContinue | ? State -eq 'Permanent').LinkLayerAddress}} }})}}",
        a.if_index
    ))
    .unwrap_or_default();
    let r = ps_items(&v["r"]);
    if !r.is_empty() {
        c.bad = json!(r);
        vec![Finding::bad("ip.route_hijack", Layer::Ip, "Network routes send internet traffic to a dead end.", v)]
    } else {
        vec![Finding::ok("ip.routes", Layer::Ip, "Network routes look normal.", v)]
    }
}

fn firewall(c: &mut Ctx) -> Vec<Finding> {
    let Ok(a) = c.wifi() else { return vec![] };
    let v = ps_json(&format!(
        r#"@{{r=@(Get-NetFirewallRule -Direction Outbound -Action Block -Enabled True -EA SilentlyContinue | ? {{
  ((($_ | Get-NetFirewallInterfaceFilter).InterfaceAlias) -contains {alias}) -or ((($_ | Get-NetFirewallInterfaceTypeFilter).InterfaceType.ToString()) -match 'Wireless') }} | % {{ @{{name=$_.Name; display=$_.DisplayName}} }})}}"#,
        alias = q(&a.name)
    ))
    .unwrap_or_default();
    let r = ps_items(&v["r"]);
    if !r.is_empty() {
        c.bad = json!(r);
        vec![Finding::bad("fw.outbound_block", Layer::Local, "A firewall rule blocks the internet on WiFi.", v)]
    } else {
        vec![Finding::ok("fw.ok", Layer::Local, "The firewall is not blocking WiFi.", v)]
    }
}

fn dns(c: &mut Ctx) -> Vec<Finding> {
    let (Some(ip), Ok(a)) = (c.ip, c.wifi()) else { return vec![] };
    let servers: Vec<Ipv4Addr> = ps_items(&ip_info(a)["dns"]).iter().filter_map(ip_of).collect();
    let mut tried = vec![];
    for s in &servers {
        match net::dns_a(*s, ip, None, PROBE_HOST) {
            Ok(r) if !r.is_empty() => {
                c.resolved = Some(r[0]);
                return vec![Finding::ok("dns.ok", Layer::Dns, "Website names can be looked up.", json!({"servers": servers, "answer": r}))];
            }
            r => tried.push(json!({"server": s, "error": r.err()})),
        }
    }
    // Configured servers failed: if public ones answer it's our config, otherwise it's upstream.
    let public = ["1.1.1.1", "8.8.8.8"].iter().find_map(|p| net::dns_a(p.parse().unwrap(), ip, None, PROBE_HOST).ok().filter(|r| !r.is_empty()));
    // `manual`: servers typed in by the user (the watcher only flags them), not the router's (DHCP).
    let manual = public.is_some() && !super::fixes::static_dns(a).is_empty();
    let ev = json!({"servers": servers, "tried": tried, "public_dns_works": public.is_some(), "manual": manual});
    match public {
        Some(r) => {
            c.resolved = Some(r[0]);
            vec![Finding::bad(router::dns_cause(&servers, c.gateway), Layer::Dns, "The name lookup (DNS) servers set on WiFi do not answer.", ev)]
        }
        None => down(c, Finding::bad("internet.unreachable", Layer::Upstream, "The router is reachable but the internet behind it is not.", ev)),
    }
}

/// `internet.unreachable` after what the router says about it (an exact cause wins the walk).
fn down(c: &Ctx, f: Finding) -> Vec<Finding> {
    let (Some(ip), Some(g)) = (c.ip, c.gateway) else { return vec![f] };
    let mut out = router::down(&|t, p| crate::net::socket(t, p, Some(ip), None), g, net::mac(g, ip));
    out.push(f);
    out
}

/// The internet works: what may still slow it (a weak or crowded WiFi, the router's 5 GHz unused, two routers in a
/// row), and who the router is. Every WLAN call here needs Location consent: without it, no WiFi facts at all.
fn router_probe(c: &mut Ctx) -> Vec<Finding> {
    let (Some(ip), Some(g)) = (c.ip, c.gateway) else { return vec![] };
    let wifi = c.wlan_guid().and_then(|guid| {
        let w = Wlan::open().ok()?;
        let signal = w.networks(&guid).ok()?.into_iter().find(|n| n.connected)?.signal.min(100) as u8;
        // The scan is a bonus: the signal alone still tells a weak WiFi.
        let rows = w.bss_list(&guid).unwrap_or_default();
        Some(router::wifi_of_scan(signal, w.current_bssid(&guid).ok(), &rows))
    });
    router::quality(&|t, p| crate::net::socket(t, p, Some(ip), None), g, net::mac(g, ip), wifi.as_ref(), c.speed.as_ref())
}

/// Only in a run the user started for it (`speed::ASK`): download speed and latency over WiFi. The walk gets here only
/// when nothing before it failed, so the internet works.
fn speed(c: &mut Ctx) -> Vec<Finding> {
    let Some(ip) = c.ip.filter(|_| c.answers.contains_key(crate::speed::ASK)) else { return vec![] };
    let m = crate::speed::measure(&|t, p| crate::net::socket(t, p, Some(ip), None));
    c.speed = m.as_ref().ok().cloned();
    vec![crate::speed::finding(&m)]
}

/// host:port reachable within 2s (from Wi-Fi unless the target is loopback).
pub fn reachable(hostport: &str, src: Option<Ipv4Addr>) -> bool {
    let Ok(addrs) = hostport.to_socket_addrs() else { return false };
    addrs.filter_map(|a| match a {
        std::net::SocketAddr::V4(v4) => Some(v4),
        _ => None,
    })
    .any(|a: SocketAddrV4| net::tcp(a, src.filter(|_| !a.ip().is_loopback()), None, Duration::from_secs(2)).is_ok())
}

pub fn proxy_users() -> Value {
    ps_json(
        r"@{u=@(Get-ChildItem Registry::HKEY_USERS | ? { $_.PSChildName -match '^S-1-5-21-[\d-]+$' } | % { $p = Get-ItemProperty ('Registry::HKEY_USERS\' + $_.PSChildName + '\Software\Microsoft\Windows\CurrentVersion\Internet Settings') -EA SilentlyContinue; @{sid=$_.PSChildName; enable=[int]$p.ProxyEnable; server=$p.ProxyServer; pac=$p.AutoConfigURL} })}",
    )
    .unwrap_or_default()
}

fn proxy(c: &mut Ctx) -> Vec<Finding> {
    let v = proxy_users();
    let mut dead = vec![];
    for u in &ps_items(&v["u"]) {
        let mut bad = false;
        if u["enable"] == 1 {
            bad |= proxy_targets(u["server"].as_str().unwrap_or("")).iter().any(|t| !reachable(t, c.ip));
        }
        if let Some(hp) = u["pac"].as_str().and_then(url_hostport) {
            bad |= !reachable(&hp, c.ip);
        }
        if bad {
            dead.push(u.clone());
        }
    }
    if dead.is_empty() {
        vec![Finding::ok("proxy.ok", Layer::Local, "No broken proxy is set.", v)]
    } else {
        c.bad = json!(dead);
        vec![Finding::bad("proxy.dead", Layer::Local, "Web browsing is sent through a proxy that does not work.", json!({"users": dead}))]
    }
}

pub const HOSTS: &str = r"C:\Windows\System32\drivers\etc\hosts";

fn hosts(_: &mut Ctx) -> Vec<Finding> {
    let text = std::fs::read_to_string(HOSTS).unwrap_or_default();
    let bad: Vec<&str> = text.lines().filter(|l| hijacked_line(l)).collect();
    if bad.is_empty() {
        vec![Finding::ok("dns.hosts", Layer::Dns, "The hosts file is clean.", json!({}))]
    } else {
        vec![Finding::bad("dns.hosts_hijack", Layer::Dns, "The hosts file redirects important websites.", json!({"lines": bad}))]
    }
}

fn internet(c: &mut Ctx) -> Vec<Finding> {
    let l = Layer::Upstream;
    let (Some(ip), Some(target)) = (c.ip, c.resolved) else { return vec![] };
    match net::http_get(target, ip, None, PROBE_HOST, "/connecttest.txt") {
        Ok((_, body)) if body.contains("Microsoft Connect Test") => {
            vec![Finding::ok("internet.ok", l, "The internet works over WiFi.", json!({"via": target}))]
        }
        Ok((status, _)) => vec![Finding::bad("internet.captive_portal", l, "This WiFi wants you to sign in on a web page first.", json!({"status": status}))],
        Err(e) => down(c, Finding::bad("internet.unreachable", l, "The internet does not answer.", json!({"error": e}))),
    }
}
