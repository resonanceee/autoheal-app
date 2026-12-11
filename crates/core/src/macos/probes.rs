//! Internet probes, in layer order. Ids are the `id`s in rules/macos/internet.toml.

use super::{Ctx, is_root, net, run, sc, wifi};
use crate::engine::Probe;
use crate::net::Hotspot;
use crate::{Finding, Layer, router};
use serde_json::{Value, json};
use std::net::{Ipv4Addr, ToSocketAddrs};
use std::time::Duration;

pub const PROBES: &[Probe<Ctx>] = &[
    Probe { name: "wifi_interface", description: "Checking the Wi-Fi hardware and its network service", run: interface },
    Probe { name: "wifi_power", description: "Checking Wi-Fi is switched on", run: power },
    Probe { name: "wifi_info_access", description: "Checking what macOS lets Autoheal see about Wi-Fi (Location Services)", run: location },
    Probe { name: "wifi_connection", description: "Checking saved and nearby Wi-Fi networks", run: connection },
    Probe { name: "ip_config", description: "Checking the network address", run: ip_config },
    Probe { name: "gateway", description: "Checking the router answers", run: gateway },
    Probe { name: "routes", description: "Checking network routes", run: routes },
    Probe { name: "firewall", description: "Checking the packet filter firewall", run: firewall },
    Probe { name: "dns", description: "Checking website name lookup", run: dns },
    Probe { name: "proxy", description: "Checking proxy settings", run: proxy },
    Probe { name: "hosts_file", description: "Checking the hosts file", run: hosts },
    Probe { name: "internet", description: "Checking the internet", run: internet },
    Probe { name: "vpn", description: "Checking a VPN is not blocking the internet", run: vpn },
    Probe { name: "speed", description: "Measuring the internet speed", run: speed },
    Probe { name: "router", description: "Checking the router and the WiFi signal", run: router_probe },
];

pub const PROBE_HOST: &str = "captive.apple.com";
const PROBE_PATH: &str = "/hotspot-detect.html";

fn ip_of(v: &Value) -> Option<Ipv4Addr> {
    v.as_str()?.parse().ok()
}

fn ips(v: &Value) -> Vec<Ipv4Addr> {
    v.as_array().map(|a| a.iter().filter_map(ip_of).collect()).unwrap_or_default()
}

fn interface(c: &mut Ctx) -> Vec<Finding> {
    c.refresh();
    let l = Layer::Local;
    match &c.wifi {
        None => vec![Finding::bad("adapter.missing", l, "macOS can't see the Wi-Fi hardware.", json!({"iface": c.iface}))],
        Some(w) => match &w.service {
            None => vec![Finding::bad("adapter.no_service", l, "Wi-Fi is missing from the Network settings.", json!({"iface": w.name}))],
            Some(s) if !s.enabled => vec![Finding::bad("adapter.disabled", l, "Wi-Fi is switched off in the Network settings.", json!({"iface": w.name, "service": s}))],
            Some(s) => vec![Finding::ok("adapter.enabled", l, "The Wi-Fi hardware and its network service are there.", json!({"iface": w.name, "service": s}))],
        },
    }
}

fn power(c: &mut Ctx) -> Vec<Finding> {
    let Ok(w) = c.wifi() else { return vec![] };
    let Some(i) = wifi::info(Some(&w.name)) else { return vec![] };
    if i.power_on {
        vec![Finding::ok("wlan.radio_on", Layer::Local, "Wi-Fi is switched on.", json!({"iface": i.name}))]
    } else {
        vec![Finding::bad("wlan.radio_off", Layer::Local, "Wi-Fi is switched off.", json!({"iface": i.name}))]
    }
}

/// Never a failure: on macOS the Location gate hides Wi-Fi names from Autoheal, it doesn't stop Wi-Fi.
fn location(c: &mut Ctx) -> Vec<Finding> {
    let Ok(w) = c.wifi() else { return vec![] };
    let i = wifi::info(Some(&w.name));
    let visible = i.as_ref().is_none_or(|i| i.ssid_visible);
    let ev = json!({
        "ssid_visible": visible,
        "root": is_root(),
        "note": if visible { "Network names are visible." } else { "macOS hides Wi-Fi network names (SSID/BSSID) from processes without Location Services permission; Autoheal works without them." },
    });
    vec![Finding::ok("wlan.location", Layer::Local, "Autoheal can check Wi-Fi.", ev)]
}

fn connection(c: &mut Ctx) -> Vec<Finding> {
    let l = Layer::Association;
    let Ok(w) = c.wifi().cloned() else { return vec![] };
    let Some(i) = wifi::info(Some(&w.name)) else { return vec![] };
    if !i.power_on {
        return vec![];
    }
    if i.associated {
        return vec![Finding::ok("wlan.connected", l, "Connected to Wi-Fi.", json!({"rssi": i.rssi, "security": i.security, "ssid_visible": i.ssid_visible}))];
    }
    let prefs = wifi::preferred(&w.name);
    let mut ev = json!({"preferred_count": prefs.len()});
    let Some(first) = prefs.first().cloned() else {
        return vec![Finding::bad("wlan.no_profile", l, "This Mac has no saved Wi-Fi network.", ev)];
    };
    // Directed scans (the Wi-Fi is down anyway): the first few saved networks, most preferred first.
    let mut blind = false;
    for p in prefs.iter().take(3) {
        match wifi::in_range(&w.name, p) {
            Ok(n) if n > 0 => {
                c.target = Some(p.clone());
                return vec![not_joined(p, ev, true)];
            }
            Ok(_) => {}
            Err(e) => {
                blind = true;
                ev["scan_error"] = json!(e);
            }
        }
    }
    if blind {
        // Can't see what's nearby: try the most preferred network.
        c.target = Some(first.clone());
        return vec![not_joined(&first, ev, false)];
    }
    vec![Finding::bad("wlan.ssid_absent", l, "The Wi-Fi networks this Mac knows are not in range.", ev)]
}

/// Not joined to the saved network `ssid`, which is nearby (`nearby`; else it may be). A phone's hotspot is no router
/// (its own rules: the phone's settings, issue #27), and an iPhone's needs Bluetooth on the Mac (Instant Hotspot).
fn not_joined(ssid: &str, ev: Value, nearby: bool) -> Finding {
    let bt = || super::bluetooth::power_of(&super::bluetooth::report()).id == "bluetooth.off";
    not_joined_of(ssid, ev, nearby, bt)
}

pub fn not_joined_of(ssid: &str, mut ev: Value, nearby: bool, bluetooth_off: impl FnOnce() -> bool) -> Finding {
    let l = Layer::Association;
    ev["ssid"] = json!(ssid);
    match crate::net::phone_hotspot(ssid) {
        Some(h) => {
            ev["hotspot"] = json!(if h == Hotspot::Apple { "apple" } else { "android" });
            if h == Hotspot::Apple && bluetooth_off() {
                ev["bluetooth"] = json!("off");
                return Finding::bad("wlan.hotspot_bluetooth_off", l, &format!("Not connected to the iPhone hotspot \"{ssid}\": Bluetooth is switched off."), ev);
            }
            Finding::bad("wlan.hotspot_not_connected", l, &format!("Not connected to the phone hotspot \"{ssid}\"."), ev)
        }
        None if nearby => Finding::bad("wlan.not_connected", l, &format!("Not connected to \"{ssid}\" even though it is nearby."), ev),
        None => Finding::bad("wlan.not_connected", l, &format!("Not connected to \"{ssid}\"."), ev),
    }
}

pub struct Ipv4 {
    pub method: Option<String>,
    pub setup: Value,
    pub addrs: Vec<Ipv4Addr>,
    pub masks: Vec<Ipv4Addr>,
    pub router: Option<Ipv4Addr>,
}

/// Configured method (Setup:) and live addresses/router (State:) of the Wi-Fi service.
pub fn ipv4(c: &Ctx) -> Option<Ipv4> {
    let (w, s) = (c.wifi().ok()?, c.service().ok()?);
    let setup = sc::get(&format!("Setup:/Network/Service/{}/IPv4", s.id));
    let st = sc::get(&format!("State:/Network/Interface/{}/IPv4", w.name));
    let svc = sc::get(&format!("State:/Network/Service/{}/IPv4", s.id));
    Some(Ipv4 {
        method: setup["ConfigMethod"].as_str().map(String::from),
        router: ip_of(&svc["Router"]).or_else(|| ip_of(&setup["Router"])),
        addrs: ips(&st["Addresses"]),
        masks: ips(&st["SubnetMasks"]),
        setup,
    })
}

pub fn same_subnet(a: Ipv4Addr, b: Ipv4Addr, mask: Ipv4Addr) -> bool {
    let m = u32::from(mask);
    u32::from(a) & m == u32::from(b) & m
}

fn gateway_up(c: &Ctx, gw: Ipv4Addr) -> bool {
    let Ok(w) = c.wifi() else { return false };
    run("ping", &["-c", "1", "-t", "2", "-b", &w.name, &gw.to_string()]).is_ok() || net::host_up(gw, c.via())
}

fn ip_config(c: &mut Ctx) -> Vec<Finding> {
    let l = Layer::Ip;
    let Some(mut v) = ipv4(c) else { return vec![] };
    let dhcp = matches!(v.method.as_deref(), Some("DHCP" | "BOOTP"));
    let usable = |v: &Ipv4| v.addrs.iter().enumerate().find(|(_, a)| !a.is_link_local()).map(|(n, a)| (*a, v.masks.get(n).copied().unwrap_or(Ipv4Addr::new(255, 255, 255, 0))));
    // DHCP may still be finishing right after a reconnect.
    for _ in 0..6 {
        if usable(&v).is_some() || !dhcp {
            break;
        }
        std::thread::sleep(Duration::from_secs(2));
        v = match ipv4(c) {
            Some(x) => x,
            None => return vec![],
        };
    }
    let ev = json!({"method": v.method, "addresses": v.addrs, "router": v.router});
    if v.method.is_none() || v.method.as_deref() == Some("Off") {
        return vec![Finding::bad("ip.ipv4_off", l, "Internet Protocol (IPv4) is switched off for Wi-Fi.", ev)];
    }
    match usable(&v) {
        None if dhcp => vec![Finding::bad("ip.dhcp_failed", l, "The router did not give this Mac an address.", ev)],
        None => vec![Finding::bad("ip.static_bad", l, "Wi-Fi has a wrong fixed address.", ev)],
        Some((ip, mask)) => {
            c.ip = Some(ip);
            c.gateway = v.router;
            if !dhcp && !v.router.is_some_and(|g| same_subnet(ip, g, mask) && gateway_up(c, g)) {
                vec![Finding::bad("ip.static_bad", l, "Wi-Fi has a wrong fixed address.", ev)]
            } else {
                vec![Finding::ok("ip.ok", l, "This Mac has a network address.", ev)]
            }
        }
    }
}

fn gateway(c: &mut Ctx) -> Vec<Finding> {
    let l = Layer::Ip;
    if c.ip.is_none() {
        return vec![];
    }
    match c.gateway {
        Some(g) if gateway_up(c, g) => {
            if let Some(via) = c.via() {
                router::prefetch(move |t, p| net::socket(t, p, Some(via)), g, gateway_mac(g));
            }
            vec![Finding::ok("ip.gateway", l, "The router answers.", json!({"gateway": g}))]
        }
        g => vec![Finding::bad("ip.gateway_unreachable", l, "The router does not answer.", json!({"gateway": g}))],
    }
}

#[derive(Debug, PartialEq, Clone, serde::Serialize, serde::Deserialize)]
pub struct Route {
    pub dest: String,
    pub gw: String,
    pub flags: String,
    pub netif: String,
}

/// `netstat -rnf inet` rows (BSD tool, same output in every locale).
pub fn parse_routes(out: &str) -> Vec<Route> {
    out.lines()
        .skip_while(|l| !l.starts_with("Destination"))
        .skip(1)
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            (f.len() >= 4).then(|| Route { dest: f[0].into(), gw: f[1].into(), flags: f[2].into(), netif: f[3].into() })
        })
        .collect()
}

/// Prefixes /1../7 cover huge chunks of the internet: classic hijack (VPN-style split default). Multicast
/// 224/4 is on every interface; interface-scoped (I) routes don't steer normal traffic.
pub fn hijack(r: &Route, iface: &str) -> bool {
    let len = r.dest.split_once('/').and_then(|(_, l)| l.parse::<u8>().ok());
    r.netif == iface && len.is_some_and(|l| (1..=7).contains(&l)) && !r.dest.starts_with("224") && !r.flags.contains('I')
}

/// `128.0/1` -> `128.0.0.0/1`, the form `route` takes.
pub fn full_prefix(dest: &str) -> String {
    let (net, len) = dest.split_once('/').unwrap_or((dest, "32"));
    let mut o: Vec<&str> = net.split('.').collect();
    o.resize(4, "0");
    format!("{}/{len}", o.join("."))
}

fn routes(c: &mut Ctx) -> Vec<Finding> {
    let Ok(w) = c.wifi() else { return vec![] };
    let all = parse_routes(&run("netstat", &["-rnf", "inet"]).unwrap_or_default());
    let bad: Vec<&Route> = all.iter().filter(|r| hijack(r, &w.name)).collect();
    let v = json!({"routes": bad});
    if bad.is_empty() {
        vec![Finding::ok("ip.routes", Layer::Ip, "Network routes look normal.", v)]
    } else {
        c.bad = json!(bad);
        vec![Finding::bad("ip.route_hijack", Layer::Ip, "Network routes send internet traffic to a dead end.", v)]
    }
}

/// A packet filter rule that drops outgoing traffic on `iface` (or on every interface).
pub fn blocks_out(rule: &str, iface: &str) -> bool {
    let r = format!(" {} ", rule.trim());
    r.starts_with(" block ") && !r.contains(" in ") && (!r.contains(" on ") || r.contains(&format!(" on {iface} ")))
}

fn firewall(c: &mut Ctx) -> Vec<Finding> {
    let Ok(w) = c.wifi() else { return vec![] };
    let l = Layer::Local;
    if !is_root() {
        return vec![Finding::ok("fw.ok", l, "The packet filter can only be checked as administrator.", json!({"checked": false}))];
    }
    let enabled = run("pfctl", &["-s", "info"]).is_ok_and(|o| o.lines().any(|x| x.starts_with("Status: Enabled")));
    let rules: Vec<String> =
        if enabled { run("pfctl", &["-a", "*", "-s", "rules"]).unwrap_or_default().lines().filter(|r| blocks_out(r, &w.name)).map(|r| r.trim().to_string()).collect() } else { vec![] };
    let ev = json!({"checked": true, "pf_enabled": enabled, "blocking_rules": rules});
    if rules.is_empty() {
        vec![Finding::ok("fw.ok", l, "The firewall is not blocking Wi-Fi.", ev)]
    } else {
        vec![Finding::bad("fw.outbound_block", l, "A packet filter rule blocks the internet on Wi-Fi.", ev)]
    }
}

fn dns(c: &mut Ctx) -> Vec<Finding> {
    let (Some(via), Ok(s)) = (c.via(), c.service()) else { return vec![] };
    let servers = ips(&sc::get(&format!("State:/Network/Service/{}/DNS", s.id))["ServerAddresses"]);
    let mut tried = vec![];
    for s in &servers {
        match net::dns_a(*s, Some(via), PROBE_HOST) {
            Ok(r) if !r.is_empty() => {
                c.resolved = Some(r[0]);
                return vec![Finding::ok("dns.ok", Layer::Dns, "Website names can be looked up.", json!({"servers": servers, "answer": r}))];
            }
            r => tried.push(json!({"server": s, "error": r.err()})),
        }
    }
    // Configured servers failed: if public ones answer it's our config, otherwise it's upstream.
    let public = [Ipv4Addr::new(1, 1, 1, 1), Ipv4Addr::new(8, 8, 8, 8)].iter().find_map(|p| net::dns_a(*p, Some(via), PROBE_HOST).ok().filter(|r| !r.is_empty()));
    // `manual`: servers typed into Network settings (the watcher only flags them), not the router's.
    let manual = !super::fixes::manual_dns(&s.id).is_empty();
    let ev = json!({"servers": servers, "tried": tried, "public_dns_works": public.is_some(), "manual": manual});
    match public {
        Some(r) => {
            c.resolved = Some(r[0]);
            vec![Finding::bad(router::dns_cause(&servers, c.gateway), Layer::Dns, "The name lookup (DNS) servers set on Wi-Fi do not answer.", ev)]
        }
        None => down(c, Finding::bad("internet.unreachable", Layer::Upstream, "The router is reachable but the internet behind it is not.", ev)),
    }
}

/// The router's MAC from the ARP table (`? (192.168.1.1) at f0:1b:24:00:00:01 on en0 ...`).
pub fn arp_mac(out: &str) -> Option<String> {
    let w: Vec<&str> = out.split_whitespace().collect();
    let i = w.iter().position(|x| *x == "at")?;
    w.get(i + 1).filter(|m| m.contains(':')).map(|m| m.to_string())
}

fn gateway_mac(g: Ipv4Addr) -> Option<String> {
    run("arp", &["-n", &g.to_string()]).ok().and_then(|o| arp_mac(&o))
}

/// `internet.unreachable` after what the router says about it (an exact cause wins the walk).
fn down(c: &Ctx, f: Finding) -> Vec<Finding> {
    let (Some(via), Some(g)) = (c.via(), c.gateway) else { return vec![f] };
    let mut out = router::down(&|t, p| net::socket(t, p, Some(via)), g, gateway_mac(g));
    out.push(f);
    out
}

/// The internet works: what may still slow it (weak or crowded Wi-Fi, two routers in a row), and who the router is.
fn router_probe(c: &mut Ctx) -> Vec<Finding> {
    let (Some(via), Some(g), Ok(w)) = (c.via(), c.gateway, c.wifi()) else { return vec![] };
    let wifi = wifi::radio(&w.name);
    router::quality(&|t, p| net::socket(t, p, Some(via)), g, gateway_mac(g), wifi.as_ref(), c.speed.as_ref())
}

/// Only in a run the user started for it (`speed::ASK`): download speed and latency over Wi-Fi. The walk gets here
/// only when nothing before it failed, so the internet works.
fn speed(c: &mut Ctx) -> Vec<Finding> {
    let Some(via) = c.via().filter(|_| c.answers.contains_key(crate::speed::ASK)) else { return vec![] };
    let m = crate::speed::measure(&|t, p| net::socket(t, p, Some(via)));
    c.speed = m.as_ref().ok().cloned();
    vec![crate::speed::finding(&m)]
}

/// host:port reachable within 2s over Wi-Fi (loopback targets through the system).
pub fn reachable(hostport: &str, via: Option<net::Via>) -> bool {
    let Ok(addrs) = hostport.to_socket_addrs() else { return false };
    addrs
        .filter_map(|a| match a {
            std::net::SocketAddr::V4(v4) => Some(v4),
            _ => None,
        })
        .any(|a| net::tcp(a, via.filter(|_| !a.ip().is_loopback()), Duration::from_secs(2)).is_ok())
}

pub fn url_hostport(url: &str) -> Option<String> {
    let rest = url.split("://").nth(1)?;
    let hp = rest.split('/').next()?;
    Some(if hp.contains(':') { hp.into() } else { format!("{hp}:{}", if url.starts_with("https") { 443 } else { 80 }) })
}

/// (networksetup state flag, SC enable key, host key, port key) per proxy kind.
pub const PROXY_KINDS: [(&str, &str, &str, &str); 3] = [
    ("-setwebproxystate", "HTTPEnable", "HTTPProxy", "HTTPPort"),
    ("-setsecurewebproxystate", "HTTPSEnable", "HTTPSProxy", "HTTPSPort"),
    ("-setsocksfirewallproxystate", "SOCKSEnable", "SOCKSProxy", "SOCKSPort"),
];

/// The networksetup state flags of enabled proxies on the Wi-Fi service that don't answer.
pub fn dead_proxies(p: &Value, alive: &dyn Fn(&str) -> bool) -> Vec<&'static str> {
    let mut dead: Vec<&str> = PROXY_KINDS
        .iter()
        .filter(|(_, en, host, port)| p[*en] == 1 && !alive(&format!("{}:{}", p[*host].as_str().unwrap_or(""), p[*port].as_i64().unwrap_or(80))))
        .map(|(flag, ..)| *flag)
        .collect();
    if p["ProxyAutoConfigEnable"] == 1 && !p["ProxyAutoConfigURLString"].as_str().and_then(url_hostport).is_some_and(|hp| alive(&hp)) {
        dead.push("-setautoproxystate");
    }
    dead
}

fn proxy(c: &mut Ctx) -> Vec<Finding> {
    let Ok(s) = c.service() else { return vec![] };
    let p = sc::get(&format!("Setup:/Network/Service/{}/Proxies", s.id));
    let via = c.via();
    let dead = dead_proxies(&p, &|hp| reachable(hp, via));
    if dead.is_empty() {
        vec![Finding::ok("proxy.ok", Layer::Local, "No broken proxy is set.", p)]
    } else {
        c.bad = json!(dead);
        vec![Finding::bad("proxy.dead", Layer::Local, "Web browsing is sent through a proxy that does not work.", json!({"proxies": p, "dead": dead}))]
    }
}

pub const HOSTS: &str = "/etc/hosts";
/// Domains whose hosts-file override breaks connectivity checks or common sites.
const GUARDED: &[&str] = &[
    "apple.com", "icloud.com", "google.com", "gstatic.com", "youtube.com", "facebook.com", "microsoft.com", "live.com", "bing.com",
    "amazon.com", "cloudflare.com", "wikipedia.org",
];

pub fn hijacked_line(line: &str) -> bool {
    let line = line.split('#').next().unwrap_or("");
    let mut parts = line.split_whitespace();
    if parts.next().is_none() {
        return false;
    }
    parts.any(|h| {
        let h = h.to_ascii_lowercase();
        GUARDED.iter().any(|d| h == *d || h.ends_with(&format!(".{d}")))
    })
}

fn hosts(_: &mut Ctx) -> Vec<Finding> {
    let text = std::fs::read_to_string(HOSTS).unwrap_or_default();
    let bad: Vec<&str> = text.lines().filter(|l| hijacked_line(l)).collect();
    if bad.is_empty() {
        vec![Finding::ok("dns.hosts", Layer::Dns, "The hosts file is clean.", json!({}))]
    } else {
        vec![Finding::bad("dns.hosts_hijack", Layer::Dns, "The hosts file redirects important websites.", json!({"lines": bad}))]
    }
}

fn check(target: Ipv4Addr, via: Option<net::Via>) -> Result<(String, bool), String> {
    net::http_get(target, via, PROBE_HOST, PROBE_PATH).map(|(status, body)| (status, body.contains("Success")))
}

fn internet(c: &mut Ctx) -> Vec<Finding> {
    let l = Layer::Upstream;
    let (Some(via), Some(target)) = (c.via(), c.resolved) else { return vec![] };
    match check(target, Some(via)) {
        Ok((_, true)) => vec![Finding::ok("internet.ok", l, "The internet works over Wi-Fi.", json!({"via": target}))],
        Ok((status, false)) => vec![Finding::bad("internet.captive_portal", l, "This Wi-Fi wants you to sign in on a web page first.", json!({"status": status}))],
        Err(e) => down(c, Finding::bad("internet.unreachable", l, "The internet does not answer.", json!({"error": e}))),
    }
}

/// Wi-Fi works (the internet probe passed); does the system's own path, which a VPN may capture, work too?
fn vpn(c: &mut Ctx) -> Vec<Finding> {
    let (Ok(w), Some(target)) = (c.wifi(), c.resolved) else { return vec![] };
    let route_if = run("route", &["-n", "get", &target.to_string()])
        .ok()
        .and_then(|o| o.lines().find_map(|l| l.trim().strip_prefix("interface:").map(|s| s.trim().to_string())));
    let ev = json!({"route_interface": route_if});
    let elsewhere = route_if.as_deref().is_some_and(|i| i != w.name);
    if elsewhere && !matches!(check(target, None), Ok((_, true))) {
        vec![Finding::bad("ip.vpn_blocking", Layer::Upstream, "Wi-Fi works, but a VPN or other connection takes the internet traffic and does not pass it on.", ev)]
    } else {
        vec![Finding::ok("ip.vpn", Layer::Upstream, "No VPN is blocking the internet.", ev)]
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn router_mac_from_arp() {
        assert_eq!(super::arp_mac("? (192.168.1.1) at f0:1b:24:00:00:01 on en0 ifscope [ethernet]\n").as_deref(), Some("f0:1b:24:00:00:01"));
        assert_eq!(super::arp_mac("? (192.168.1.1) at (incomplete) on en0 ifscope [ethernet]\n"), None);
        assert_eq!(super::arp_mac("192.168.1.1 (192.168.1.1) -- no entry\n"), None);
    }

    use super::*;

    #[test]
    fn phone_hotspot_not_joined() {
        let ev = || json!({"preferred_count": 42});
        // The owner's Mac (issue #27): "iPhone" nearby, Bluetooth off.
        let f = not_joined_of("iPhone", ev(), true, || true);
        assert_eq!((f.id.as_str(), f.evidence["ssid"].as_str(), f.evidence["bluetooth"].as_str()), ("wlan.hotspot_bluetooth_off", Some("iPhone"), Some("off")));
        assert_eq!(not_joined_of("Anna's iPhone", ev(), false, || false).id, "wlan.hotspot_not_connected");
        // Bluetooth plays no part for an Android phone's hotspot: not even read.
        assert_eq!(not_joined_of("Galaxy S21", ev(), true, || panic!("Bluetooth read")).id, "wlan.hotspot_not_connected");
        assert_eq!(not_joined_of("HomeWiFi-1234", ev(), true, || panic!("Bluetooth read")).id, "wlan.not_connected");
        let rules = crate::engine::Rules::parse(super::super::RULES).unwrap();
        for id in ["wlan.hotspot_bluetooth_off", "wlan.hotspot_not_connected"] {
            let r = rules.find(id).unwrap().filled(&json!({"ssid": "iPhone"}));
            assert!(!r.steps.iter().any(|s| s.contains("router")), "{id}: a phone is no router");
            assert!(r.problem.contains("\"iPhone\""), "{id}");
        }
        assert!(rules.find("wlan.hotspot_bluetooth_off").unwrap().steps[0].contains("Bluetooth"));
    }

    #[test]
    fn hosts_detection() {
        assert!(hijacked_line("10.0.0.1 captive.apple.com"));
        assert!(hijacked_line("0.0.0.0\tGoogle.com www.example.org"));
        assert!(!hijacked_line("# 1.2.3.4 captive.apple.com"));
        assert!(!hijacked_line("127.0.0.1 localhost"));
        assert!(!hijacked_line("255.255.255.255 broadcasthost"));
        assert!(!hijacked_line("1.2.3.4 notapple.com"));
    }

    const NETSTAT: &str = "Routing tables\n\nInternet:\nDestination        Gateway            Flags               Netif Expire\n\
default            192.168.1.1        UGScg                 en0       \n\
default            link#24            UCSIg               utun6       \n\
0/1                10.9.9.9           UGSc                  en0       \n\
128.0/1            10.9.9.9           UGSc                  en0       \n\
0/1                link#24            UCSI                utun6       \n\
224.0.0/4          link#14            UmCS                  en0      !\n\
192.168.1          link#14            UCS                   en0      !\n";

    #[test]
    fn route_hijack_detection() {
        let r = parse_routes(NETSTAT);
        assert_eq!(r.len(), 7);
        let bad: Vec<_> = r.iter().filter(|x| hijack(x, "en0")).map(|x| full_prefix(&x.dest)).collect();
        assert_eq!(bad, ["0.0.0.0/1", "128.0.0.0/1"]);
        assert!(r.iter().filter(|x| hijack(x, "utun6")).count() == 0, "scoped VPN routes are not a hijack");
    }

    #[test]
    fn pf_rules() {
        assert!(blocks_out("block drop out quick on en0 all", "en0"));
        assert!(blocks_out("block return all", "en0"));
        assert!(!blocks_out("block drop in on en0 all", "en0"));
        assert!(!blocks_out("block drop out on en5 all", "en0"));
        assert!(!blocks_out("pass out all", "en0"));
    }

    #[test]
    fn proxy_checks() {
        let p = json!({"HTTPEnable": 1, "HTTPProxy": "127.0.0.1", "HTTPPort": 9, "HTTPSEnable": 1, "HTTPSProxy": "good", "HTTPSPort": 8080, "SOCKSEnable": 0,
                       "ProxyAutoConfigEnable": 1, "ProxyAutoConfigURLString": "http://wpad/wpad.dat"});
        let alive = |hp: &str| hp == "good:8080";
        assert_eq!(dead_proxies(&p, &alive), ["-setwebproxystate", "-setautoproxystate"]);
        assert!(dead_proxies(&json!({"ExceptionsList": ["*.local"], "FTPPassive": 1}), &alive).is_empty());
        assert_eq!(url_hostport("https://x/y.pac").unwrap(), "x:443");
    }

    #[test]
    fn subnet() {
        let ip = |s: &str| s.parse::<Ipv4Addr>().unwrap();
        assert!(same_subnet(ip("192.168.1.50"), ip("192.168.1.1"), ip("255.255.255.0")));
        assert!(!same_subnet(ip("10.9.9.9"), ip("192.168.1.1"), ip("255.255.255.0")));
    }
}
