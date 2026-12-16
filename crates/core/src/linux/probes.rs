//! Probes, in layer order. Each returns findings; the first failing finding with a
//! rule stops the walk. Ids here are the `id`s in rules/linux/internet.toml.
//! Read-only: safe to run as a normal user (root-only checks say so and pass).

use super::{Ctx, Manager, Net};
use crate::engine::Probe;
use crate::net::{self, PROBE_HOST, hijacked_line, proxy_targets, same_subnet, url_hostport};
use crate::{Finding, Layer, router};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::net::{Ipv4Addr, SocketAddrV4, ToSocketAddrs};
use std::time::Duration;

pub const PROBES: &[Probe<Ctx>] = &[
    Probe { name: "network_device", description: "Checking the network hardware and driver", run: device },
    Probe { name: "wifi_radio", description: "Checking the WiFi radio", run: radio },
    Probe { name: "network_service", description: "Checking the network service", run: manager },
    Probe { name: "link", description: "Checking the network connection is switched on", run: link },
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

// --- Parsers (pure, tested) ---------------------------------------------------

/// `KEY:VALUE` lines of `nmcli -t -f ... device show` / `connection show` (multiline mode, values
/// not escaped). Indexed keys (`IP4.DNS[2]`) collect under their base name, in order.
pub fn nm_fields(text: &str) -> HashMap<String, Vec<String>> {
    let mut m: HashMap<String, Vec<String>> = HashMap::new();
    for line in text.lines() {
        if let Some((k, v)) = line.split_once(':') {
            let k = k.split('[').next().unwrap_or(k);
            m.entry(k.into()).or_default().push(v.into());
        }
    }
    m
}

pub fn nm_first(f: &HashMap<String, Vec<String>>, k: &str) -> String {
    f.get(k).and_then(|v| v.first()).cloned().unwrap_or_default()
}

/// One row of `nmcli -t` tabular output: split on unescaped ':', with `\:` and `\\` unescaped.
pub fn nm_row(line: &str) -> Vec<String> {
    let (mut out, mut cur, mut esc) = (vec![], String::new(), false);
    for ch in line.chars() {
        match (esc, ch) {
            (true, _) => {
                cur.push(ch);
                esc = false;
            }
            (false, '\\') => esc = true,
            (false, ':') => out.push(std::mem::take(&mut cur)),
            _ => cur.push(ch),
        }
    }
    out.push(cur);
    out
}

/// NetworkManager device state number from `GENERAL.STATE` ("100 (connected)").
pub fn nm_state(s: &str) -> u32 {
    s.split_whitespace().next().and_then(|n| n.parse().ok()).unwrap_or(0)
}

/// `systemctl show -p ... unitA unitB`: one Key=Value block per unit, separated by a blank line.
pub fn unit_blocks(text: &str) -> Vec<HashMap<String, String>> {
    text.split("\n\n").map(|b| b.lines().filter_map(|l| l.split_once('=')).map(|(k, v)| (k.into(), v.into())).collect()).collect()
}

/// IPv4 (address, prefix length) pairs from `ip -j addr show`.
pub fn v4_addrs(v: &Value) -> Vec<(Ipv4Addr, u32)> {
    v.as_array()
        .into_iter()
        .flatten()
        .flat_map(|l| l["addr_info"].as_array().cloned().unwrap_or_default())
        .filter(|a| a["family"] == "inet")
        .filter_map(|a| Some((a["local"].as_str()?.parse().ok()?, a["prefixlen"].as_u64()? as u32)))
        .collect()
}

fn usable(addrs: &[(Ipv4Addr, u32)]) -> Option<(Ipv4Addr, u32)> {
    addrs.iter().copied().find(|(ip, _)| !ip.is_link_local())
}

/// Gateway of the lowest-metric default route in `ip -j route show default`.
pub fn default_gateway(v: &Value) -> Option<Ipv4Addr> {
    default_route(v)?["gateway"].as_str()?.parse().ok()
}

/// The default route in use (`ip -j -4 route show default`): the lowest metric one with a gateway.
pub fn default_route(v: &Value) -> Option<&Value> {
    v.as_array()?.iter().filter(|r| r["gateway"].is_string()).min_by_key(|r| r["metric"].as_u64().unwrap_or(0))
}

/// A neighbour entry with a link-layer address that is not failed: the router answered ARP.
pub fn neigh_ok(v: &Value) -> bool {
    v.as_array().into_iter().flatten().any(|n| {
        let st = n["state"].as_array().cloned().unwrap_or_default();
        n["lladdr"].is_string() && !st.iter().any(|s| s == "FAILED" || s == "INCOMPLETE")
    })
}

/// Routes covering huge chunks of the internet (/1../7, VPN-style split default) on `dev`, or
/// blackhole/unreachable/prohibit ones on any device. 224.0.0.0/4 is the normal multicast route.
pub fn hijacks(routes: &Value, dev: &str) -> Vec<Value> {
    routes
        .as_array()
        .into_iter()
        .flatten()
        .filter(|r| {
            let dst = r["dst"].as_str().unwrap_or("");
            let len: u32 = dst.split_once('/').and_then(|(_, l)| l.parse().ok()).unwrap_or(0);
            let dead_type = matches!(r["type"].as_str(), Some("blackhole" | "unreachable" | "prohibit"));
            (1..=7).contains(&len) && dst != "224.0.0.0/4" && (r["dev"] == dev || dead_type)
        })
        .cloned()
        .collect()
}

/// Output-hook chains with policy drop, and output rules that drop/reject everything (optionally
/// only on `dev`) in `nft -j list ruleset`. Narrower rules (a port, an address) are left alone.
pub fn nft_blocks(v: &Value, dev: &str) -> Vec<Value> {
    let items = v["nftables"].as_array().cloned().unwrap_or_default();
    let key = |o: &Value, name: &str| (o["family"].clone(), o["table"].clone(), o[name].clone());
    let out_chains: Vec<_> = items.iter().filter_map(|i| i.get("chain")).filter(|c| c["hook"] == "output").collect();
    let mut bad: Vec<Value> = out_chains.iter().filter(|c| c["policy"] == "drop").map(|c| json!({"nft_chain": c})).collect();
    for r in items.iter().filter_map(|i| i.get("rule")) {
        if !out_chains.iter().any(|c| key(c, "name") == key(r, "chain")) {
            continue;
        }
        let expr = r["expr"].as_array().cloned().unwrap_or_default();
        let verdict = expr.iter().any(|e| e.get("drop").is_some() || e.get("reject").is_some());
        let broad = expr.iter().all(|e| {
            let m = &e["match"];
            e.get("counter").is_some()
                || e.get("drop").is_some()
                || e.get("reject").is_some()
                || (m["op"] == "==" && matches!(m["left"]["meta"]["key"].as_str(), Some("oifname" | "oif")) && m["right"] == dev)
        });
        if verdict && broad {
            bad.push(json!({"nft_rule": r}));
        }
    }
    bad
}

/// Same for `iptables -S OUTPUT` (legacy iptables when nft is missing).
pub fn iptables_blocks(text: &str, dev: &str) -> Vec<Value> {
    let mut bad = vec![];
    for line in text.lines() {
        let t: Vec<&str> = line.split_whitespace().collect();
        if t.len() == 3 && t[0] == "-P" && t[1] == "OUTPUT" && t[2] == "DROP" {
            bad.push(json!({"iptables_policy": "DROP"}));
            continue;
        }
        if t.len() < 2 || t[0] != "-A" || t[1] != "OUTPUT" {
            continue;
        }
        let (mut target, mut only_dev, mut i) = (None, true, 2);
        while i + 1 < t.len() {
            match t[i] {
                "-j" => target = Some(t[i + 1]),
                "-o" => only_dev &= t[i + 1] == dev,
                "--reject-with" => {}
                _ => only_dev = false,
            }
            i += 2;
        }
        if only_dev && i == t.len() && matches!(target, Some("DROP" | "REJECT")) {
            bad.push(json!({"iptables_rule": line}));
        }
    }
    bad
}

/// `nameserver` IPv4 addresses in resolv.conf, minus local stubs (127.0.0.53, dnsmasq).
pub fn resolv_conf_servers(text: &str) -> Vec<Ipv4Addr> {
    text.lines()
        .filter_map(|l| {
            let mut p = l.split_whitespace();
            (p.next()? == "nameserver").then_some(())?;
            p.next()?.parse::<Ipv4Addr>().ok().filter(|ip| !ip.is_loopback())
        })
        .collect()
}

pub const PROXY_VARS: &[&str] = &["http_proxy", "https_proxy", "all_proxy", "HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY"];

/// (variable, value) proxy settings in an environment file (`/etc/environment`: KEY=value, maybe quoted).
pub fn env_file_proxies(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|l| {
            let (k, v) = l.trim().trim_start_matches("export ").split_once('=')?;
            let v = v.trim().trim_matches(|c| c == '"' || c == '\'');
            (PROXY_VARS.contains(&k.trim()) && !v.is_empty()).then(|| (k.trim().to_string(), v.to_string()))
        })
        .collect()
}

/// host:port of a proxy value: a URL (`http://p:3128/`) or bare `host:port`.
pub fn proxy_hostport(v: &str) -> Option<String> {
    if v.contains("://") { url_hostport(v) } else { proxy_targets(v).into_iter().next() }
}

// --- Probes --------------------------------------------------------------------

fn sys_link_name(c: &Ctx, p: &str) -> Option<String> {
    std::fs::read_link(c.path(p)).ok()?.file_name().map(|n| n.to_string_lossy().into_owned())
}

fn device(c: &mut Ctx) -> Vec<Finding> {
    c.refresh();
    let l = Layer::Local;
    if let Some(d) = c.dev.clone().filter(|d| c.path(&format!("/sys/class/net/{d}")).exists()) {
        let ev = json!({
            "iface": d, "wireless": c.wireless,
            "driver": sys_link_name(c, &format!("/sys/class/net/{d}/device/driver")),
            "module": sys_link_name(c, &format!("/sys/class/net/{d}/device/driver/module")),
        });
        return vec![Finding::ok("device.ok", l, "The network hardware is working.", ev)];
    }
    // No interface: WiFi hardware on PCI (class 0x0280xx) that no driver claimed?
    let mut unbound = vec![];
    for e in std::fs::read_dir(c.path("/sys/bus/pci/devices")).into_iter().flatten().flatten() {
        let p = e.path();
        if std::fs::read_to_string(p.join("class")).is_ok_and(|s| s.starts_with("0x0280")) && !p.join("driver").exists() {
            unbound.push(std::fs::read_to_string(p.join("modalias")).unwrap_or_default().trim().to_string());
        }
    }
    let ev = json!({"iface": c.dev, "unbound_wifi_pci": unbound});
    if unbound.is_empty() {
        vec![Finding::bad("device.missing", l, "The computer can't see its network hardware.", ev)]
    } else {
        c.bad = json!(unbound);
        vec![Finding::bad("device.no_driver", l, "The WiFi driver is not loaded.", ev)]
    }
}

fn radio(c: &mut Ctx) -> Vec<Finding> {
    let l = Layer::Local;
    if !c.wireless {
        return vec![];
    }
    let (mut ev, mut soft, mut hard) = (vec![], vec![], false);
    let mut entries: Vec<_> = std::fs::read_dir(c.path("/sys/class/rfkill")).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    entries.sort();
    for n in entries {
        if c.read(&format!("/sys/class/rfkill/{n}/type")) != "wlan" {
            continue;
        }
        let s = c.read(&format!("/sys/class/rfkill/{n}/soft")) == "1";
        let h = c.read(&format!("/sys/class/rfkill/{n}/hard")) == "1";
        ev.push(json!({"name": n, "soft": s, "hard": h}));
        if s {
            soft.push(n);
        }
        hard |= h;
    }
    // NetworkManager's own WiFi switch (`nmcli radio wifi off`); fails harmlessly without NM.
    let nm_off = c.run(&["nmcli", "-t", "-f", "WIFI", "general"]).is_ok_and(|o| o.trim() == "disabled");
    c.bad = json!({"rfkill": soft, "nm_wifi_off": nm_off});
    let ev = json!({"rfkill": ev, "nm_wifi_disabled": nm_off});
    if hard {
        vec![Finding::bad("wlan.radio_hw_off", l, "WiFi is switched off with a key or switch on the computer.", ev)]
    } else if !soft.is_empty() || nm_off {
        vec![Finding::bad("wlan.radio_off", l, "WiFi is switched off.", ev)]
    } else {
        vec![Finding::ok("wlan.radio_on", l, "WiFi is switched on.", ev)]
    }
}

pub const NM_UNIT: &str = "NetworkManager.service";
const NETWORKD_UNIT: &str = "systemd-networkd.service";

fn manager(c: &mut Ctx) -> Vec<Finding> {
    let l = Layer::Local;
    let Ok(out) = c.run(&["systemctl", "show", "-p", "LoadState,ActiveState,UnitFileState", NM_UNIT, NETWORKD_UNIT]) else {
        return vec![Finding::ok("net.manager", l, "No systemd here; the network is set up some other way.", json!({}))];
    };
    let b = unit_blocks(&out);
    let get = |i: usize, k: &str| b.get(i).and_then(|m| m.get(k)).cloned().unwrap_or_default();
    let ev = json!({"NetworkManager": b.first(), "systemd-networkd": b.get(1)});
    if get(0, "ActiveState") == "active" {
        c.manager = Manager::NetworkManager;
        vec![Finding::ok("net.manager", l, "NetworkManager runs the network.", ev)]
    } else if get(1, "ActiveState") == "active" {
        c.manager = Manager::Networkd;
        vec![Finding::ok("net.manager", l, "systemd-networkd runs the network.", ev)]
    } else if get(0, "LoadState") == "loaded" {
        c.bad = json!({"unit": NM_UNIT, "enabled": get(0, "UnitFileState")});
        vec![Finding::bad("net.manager_stopped", l, "NetworkManager, which runs the network, is not running.", ev)]
    } else {
        vec![Finding::ok("net.manager", l, "The network is set up by another tool (not NetworkManager or systemd-networkd).", ev)]
    }
}

fn nm_device(c: &mut Ctx, d: &str) -> HashMap<String, Vec<String>> {
    nm_fields(&c.run(&["nmcli", "-t", "-f", "GENERAL.STATE,GENERAL.CONNECTION", "device", "show", d]).unwrap_or_default())
}

fn link(c: &mut Ctx) -> Vec<Finding> {
    let l = Layer::Local;
    let Some(d) = c.dev.clone() else { return vec![] };
    let v = c.json(&["ip", "-j", "link", "show", "dev", &d]);
    let flags = v[0]["flags"].clone();
    let ev = json!({"iface": d, "flags": flags, "operstate": v[0]["operstate"]});
    if !flags.as_array().is_some_and(|f| f.iter().any(|x| x == "UP")) {
        return vec![Finding::bad("adapter.disabled", l, "The network connection is switched off.", ev)];
    }
    if c.manager == Manager::NetworkManager {
        let f = nm_device(c, &d);
        c.conn = Some(nm_first(&f, "GENERAL.CONNECTION")).filter(|s| !s.is_empty());
        // NM_DEVICE_STATE_UNMANAGED = 10
        if nm_state(&nm_first(&f, "GENERAL.STATE")) == 10 {
            return vec![Finding::bad("net.unmanaged", l, "NetworkManager is set to leave this network connection alone.", ev)];
        }
    }
    if !c.wireless && c.read(&format!("/sys/class/net/{d}/carrier")) == "0" {
        return vec![Finding::bad("link.no_carrier", l, "No network cable is plugged in.", ev)];
    }
    vec![Finding::ok("adapter.enabled", l, "The network connection is switched on.", ev)]
}

#[derive(Debug, PartialEq)]
pub struct Profile {
    pub name: String,
    pub ssid: String,
    pub autoconnect: bool,
}

/// Saved NetworkManager WiFi profiles usable on `dev` (no interface lock, or locked to it).
pub fn wifi_profiles(c: &mut Ctx, dev: &str) -> Vec<Profile> {
    profiles(c, dev, "802-11-wireless")
}

/// Saved profiles of `kind` (`802-11-wireless`, `802-3-ethernet`) usable on `dev`.
fn profiles(c: &mut Ctx, dev: &str, kind: &str) -> Vec<Profile> {
    let list = c.run(&["nmcli", "-t", "-f", "NAME,TYPE,AUTOCONNECT", "connection", "show"]).unwrap_or_default();
    let mut out = vec![];
    for row in list.lines().map(nm_row) {
        if row.len() < 3 || row[1] != kind {
            continue;
        }
        let fields = if kind == "802-11-wireless" { "802-11-wireless.ssid,connection.interface-name" } else { "connection.interface-name" };
        let f = nm_fields(&c.run(&["nmcli", "-t", "-f", fields, "connection", "show", "id", &row[0]]).unwrap_or_default());
        let lock = nm_first(&f, "connection.interface-name");
        if lock.is_empty() || lock == dev {
            out.push(Profile { name: row[0].clone(), ssid: nm_first(&f, "802-11-wireless.ssid"), autoconnect: row[2] == "yes" });
        }
    }
    out
}

/// Cable port that NetworkManager leaves idle although a profile for it is saved (disconnected by hand, or set
/// not to connect by itself). Without this a plain disconnect read as "the router gave no address".
fn wired(c: &mut Ctx, d: &str) -> Vec<Finding> {
    let l = Layer::Association;
    if c.manager != Manager::NetworkManager {
        return vec![];
    }
    let f = nm_device(c, d);
    // NM_DEVICE_STATE_DISCONNECTED = 30: usable (cable in) but idle. Other states are the link/IP probes' business.
    if nm_state(&nm_first(&f, "GENERAL.STATE")) != 30 {
        return vec![];
    }
    let Some(p) = profiles(c, d, "802-3-ethernet").into_iter().next() else { return vec![] };
    c.conn = Some(p.name.clone());
    let ev = json!({"state": nm_first(&f, "GENERAL.STATE"), "connection": p.name, "autoconnect": p.autoconnect});
    vec![if p.autoconnect {
        Finding::bad("net.not_connected", l, &format!("The cable connection \"{}\" is not in use.", p.name), ev)
    } else {
        Finding::bad("net.autoconnect_off", l, &format!("The cable connection \"{}\" is set not to connect by itself.", p.name), ev)
    }]
}

/// Networks NetworkManager last saw (no new scan: diagnose stays passive), strongest first.
pub fn nearby(c: &mut Ctx, dev: &str) -> Vec<(Net, u32)> {
    let text = c.run(&["nmcli", "-t", "-f", "SSID,SIGNAL,SECURITY", "device", "wifi", "list", "ifname", dev, "--rescan", "no"]).unwrap_or_default();
    let mut nets: Vec<(Net, u32)> = text
        .lines()
        .map(nm_row)
        .filter(|r| r.len() >= 3 && !r[0].is_empty())
        .map(|r| (Net { ssid: r[0].clone(), secured: !r[2].is_empty() && r[2] != "--" }, r[1].parse().unwrap_or(0)))
        .collect();
    nets.sort_by(|a, b| b.1.cmp(&a.1));
    nets
}

fn connection(c: &mut Ctx) -> Vec<Finding> {
    let l = Layer::Association;
    let Some(d) = c.dev.clone() else { return vec![] };
    if !c.wireless {
        return wired(c, &d);
    }
    if c.manager != Manager::NetworkManager {
        // No NetworkManager: the kernel's operstate says whether WiFi is associated.
        let up = c.read(&format!("/sys/class/net/{d}/operstate")) == "up";
        let ev = json!({"operstate": c.read(&format!("/sys/class/net/{d}/operstate"))});
        return vec![if up { Finding::ok("wlan.connected", l, "Connected to WiFi.", ev) } else { Finding::bad("wlan.not_connected", l, "Not connected to WiFi.", ev) }];
    }
    let mut f = nm_device(c, &d);
    // 40..90 = activating: give it a moment before calling it broken.
    for _ in 0..5 {
        if !(40..100).contains(&nm_state(&nm_first(&f, "GENERAL.STATE"))) {
            break;
        }
        c.sleep(1);
        f = nm_device(c, &d);
    }
    if nm_state(&nm_first(&f, "GENERAL.STATE")) == 100 {
        let conn = nm_first(&f, "GENERAL.CONNECTION");
        let ssid = nm_first(&nm_fields(&c.run(&["nmcli", "-t", "-f", "802-11-wireless.ssid", "connection", "show", "id", &conn]).unwrap_or_default()), "802-11-wireless.ssid");
        c.conn = Some(conn.clone());
        return vec![Finding::ok("wlan.connected", l, "Connected to WiFi.", json!({"connection": conn, "ssid": ssid}))];
    }
    let saved = wifi_profiles(c, &d);
    let nets = nearby(c, &d);
    let mut ev = json!({
        "state": nm_first(&f, "GENERAL.STATE"),
        "profiles": saved.iter().map(|p| json!({"name": p.name, "ssid": p.ssid, "autoconnect": p.autoconnect})).collect::<Vec<_>>(),
        "in_range": nets.iter().map(|(n, s)| json!({"ssid": n.ssid, "signal": s, "secured": n.secured})).collect::<Vec<_>>(),
    });
    // Saved networks that are nearby, strongest first.
    if let Some((p, n)) = nets.iter().find_map(|(n, _)| saved.iter().find(|p| p.ssid == n.ssid).map(|p| (p, n))) {
        c.conn = Some(p.name.clone());
        c.target = Some(n.clone());
        ev["ssid"] = json!(n.ssid);
        return vec![if !p.autoconnect {
            Finding::bad("wlan.autoconnect_off", l, &format!("WiFi is set not to join \"{}\" automatically.", n.ssid), ev)
        } else if crate::net::phone_hotspot(&n.ssid).is_some() {
            // A phone's hotspot is no router: the phone's own settings instead (issue #27).
            Finding::bad("wlan.hotspot_not_connected", l, &format!("Not connected to \"{}\" even though it is nearby.", n.ssid), ev)
        } else {
            Finding::bad("wlan.not_connected", l, &format!("Not connected to \"{}\" even though it is nearby.", n.ssid), ev)
        }];
    }
    c.conn = None;
    if !saved.is_empty() {
        return vec![Finding::bad("wlan.ssid_absent", l, "The WiFi network this computer knows is not in range.", ev)];
    }
    // Nothing saved: the network this computer was last on (our earlier reports), else the strongest secured
    // one (a password question). Never an unknown open network: joining one silently is unsafe (as on Windows).
    let last = last_ssid(c);
    c.target = nets.iter().find(|(n, _)| Some(&n.ssid) == last.as_ref()).or_else(|| nets.iter().find(|(n, _)| n.secured)).map(|(n, _)| n.clone());
    ev["target"] = json!(c.target.as_ref().map(|t| &t.ssid));
    ev["last_ssid"] = json!(last);
    vec![Finding::bad("wlan.no_profile", l, "This computer has no saved WiFi network.", ev)]
}

/// SSID of the last WiFi this computer was connected to, from the newest saved report that saw it.
fn last_ssid(c: &Ctx) -> Option<String> {
    let seen = |r: &crate::Report| r.findings.iter().find(|f| f.ok && f.id == "wlan.connected").and_then(|f| f.evidence["ssid"].as_str().filter(|s| !s.is_empty()).map(String::from));
    crate::history(&c.data.join("reports"), 1, |r| seen(r).is_some()).first().and_then(seen)
}

/// ipv4.method of the NetworkManager profile ("auto", "manual", "disabled", ...); "auto" when unknown.
fn ipv4_method(c: &mut Ctx) -> String {
    let Some(conn) = c.conn.clone().filter(|_| c.manager == Manager::NetworkManager) else { return "auto".into() };
    let m = nm_first(&nm_fields(&c.run(&["nmcli", "-t", "-f", "ipv4.method", "connection", "show", "id", &conn]).unwrap_or_default()), "ipv4.method");
    if m.is_empty() { "auto".into() } else { m }
}

fn ip_config(c: &mut Ctx) -> Vec<Finding> {
    let l = Layer::Ip;
    let Some(d) = c.dev.clone() else { return vec![] };
    let method = ipv4_method(c);
    let mut addrs = v4_addrs(&c.json(&["ip", "-j", "-4", "addr", "show", "dev", &d]));
    // DHCP may still be finishing right after a reconnect.
    for _ in 0..5 {
        if usable(&addrs).is_some() || method != "auto" {
            break;
        }
        c.sleep(1);
        addrs = v4_addrs(&c.json(&["ip", "-j", "-4", "addr", "show", "dev", &d]));
    }
    let gw = default_gateway(&c.json(&["ip", "-j", "-4", "route", "show", "default", "dev", &d]));
    let mut ev = json!({"method": method, "addrs": addrs.iter().map(|(ip, len)| format!("{ip}/{len}")).collect::<Vec<_>>(), "gateway": gw, "connection": c.conn});
    if gw.is_none() && usable(&addrs).is_some() {
        // No router here but another interface carries the internet: a deliberate local-only link
        // (multi-homed server, direct cable). Not a fault, and not ours to "repair" to DHCP.
        let all = c.json(&["ip", "-j", "-4", "route", "show", "default"]);
        if let Some(via) = all.as_array().into_iter().flatten().filter_map(|r| r["dev"].as_str()).find(|x| *x != d) {
            ev["internet_via"] = json!(via);
            return vec![Finding::ok("ip.local_only", l, &format!("This connection only reaches the local network; the internet goes through {via}."), ev)];
        }
    }
    let fixed = method == "manual" || method == "disabled";
    match usable(&addrs) {
        None if fixed => vec![Finding::bad("ip.static_bad", l, "The network connection has a wrong fixed address.", ev)],
        None => vec![Finding::bad("ip.dhcp_failed", l, "The router did not give this computer an address.", ev)],
        Some((ip, len)) => {
            c.ip = Some(ip);
            c.gateway = gw;
            if fixed && !gw.is_some_and(|g| same_subnet(ip, g, len)) {
                vec![Finding::bad("ip.static_bad", l, "The network connection has a wrong fixed address.", ev)]
            } else {
                vec![Finding::ok("ip.ok", l, "This computer has a network address.", ev)]
            }
        }
    }
}

fn gateway(c: &mut Ctx) -> Vec<Finding> {
    let l = Layer::Ip;
    let (Some(_), Some(d)) = (c.ip, c.dev.clone()) else { return vec![] };
    let Some(g) = c.gateway else {
        return vec![Finding::bad("ip.gateway_unreachable", l, "No router is set for this network connection.", json!({"gateway": null}))];
    };
    let gs = g.to_string();
    // Three tries: on a busy WiFi a single lost echo sent the Jetson lab into a needless reconnect.
    let ping = c.run(&["ping", "-n", "-c", "3", "-i", "0.2", "-W", "2", "-I", &d, &gs]).is_ok();
    // Some routers ignore ping; an ARP answer (neighbour entry with a MAC) still proves it is there.
    let arp = ping || neigh_ok(&c.json(&["ip", "-j", "neigh", "show", "to", &gs, "dev", &d]));
    let ev = json!({"gateway": g, "ping": ping, "arp": arp});
    if arp {
        if let Some(ip) = c.ip {
            let (mac, dev) = (gateway_mac(c, g, &d), d.clone());
            router::prefetch(move |t, p| net::socket(t, p, Some(ip), Some(&dev)), g, mac);
        }
        vec![Finding::ok("ip.gateway", l, "The router answers.", ev)]
    } else if ipv4_method(c) == "manual" {
        // A fixed address and router from another network (an old router, a copied setting): nothing answers.
        vec![Finding::bad("ip.static_bad", l, "The network connection has a wrong fixed address.", ev)]
    } else {
        vec![Finding::bad("ip.gateway_unreachable", l, "The router does not answer.", ev)]
    }
}

fn routes(c: &mut Ctx) -> Vec<Finding> {
    let Some(d) = c.dev.clone() else { return vec![] };
    let bad = hijacks(&c.json(&["ip", "-j", "-4", "route", "show", "table", "main"]), &d);
    if bad.is_empty() {
        vec![Finding::ok("ip.routes", Layer::Ip, "Network routes look normal.", json!({}))]
    } else {
        c.bad = json!(bad);
        vec![Finding::bad("ip.route_hijack", Layer::Ip, "Network routes send internet traffic to a dead end.", json!({"routes": bad}))]
    }
}

fn firewall(c: &mut Ctx) -> Vec<Finding> {
    let l = Layer::Local;
    let Some(d) = c.dev.clone() else { return vec![] };
    if !c.admin {
        return vec![Finding::ok("fw.unchecked", l, "The firewall was not checked: that needs admin rights.", json!({"needs_admin": true}))];
    }
    // nft sees iptables-nft rules too; legacy iptables only when nft is not installed.
    let (tool, mut bad) = match c.run(&["nft", "-j", "list", "ruleset"]) {
        Ok(t) => ("nft", nft_blocks(&serde_json::from_str(&t).unwrap_or_default(), &d)),
        Err(_) => ("iptables", iptables_blocks(&c.run(&["iptables", "-S", "OUTPUT"]).unwrap_or_default(), &d)),
    };
    // Legacy iptables (Ubuntu 22.04 with Docker, for one) filters too, and nft can't see its rules.
    if tool == "nft" && c.run(&["iptables", "-V"]).is_ok_and(|v| v.contains("legacy")) {
        bad.extend(iptables_blocks(&c.run(&["iptables", "-S", "OUTPUT"]).unwrap_or_default(), &d));
    }
    if bad.is_empty() {
        vec![Finding::ok("fw.ok", l, "The firewall is not blocking the internet.", json!({"tool": tool}))]
    } else {
        c.bad = json!(bad);
        vec![Finding::bad("fw.outbound_block", l, "A firewall rule blocks the internet.", json!({"tool": tool, "rules": bad}))]
    }
}

fn dns(c: &mut Ctx) -> Vec<Finding> {
    let (Some(ip), Some(d)) = (c.ip, c.dev.clone()) else { return vec![] };
    let mut servers: Vec<Ipv4Addr> = vec![];
    if c.manager == Manager::NetworkManager {
        let f = nm_fields(&c.run(&["nmcli", "-t", "-f", "IP4.DNS", "device", "show", &d]).unwrap_or_default());
        servers = f.get("IP4.DNS").into_iter().flatten().filter_map(|s| s.parse().ok()).collect();
    }
    let resolv = resolv_conf_servers(&c.read("/etc/resolv.conf"));
    if servers.is_empty() {
        servers = resolv.clone();
    }
    // What programs actually use (resolv.conf, systemd-resolved, VPN DNS) via the C library.
    let system: Option<String> = c.run(&["getent", "ahostsv4", PROBE_HOST]).ok().and_then(|o| Some(o.split_whitespace().next()?.to_string()));
    let mut tried = vec![];
    let mut answer = None;
    for s in &servers {
        match net::dns_a(*s, ip, Some(&d), PROBE_HOST) {
            Ok(r) if !r.is_empty() => {
                answer = Some(r);
                break;
            }
            r => tried.push(json!({"server": s, "error": r.err()})),
        }
    }
    let mut sys_ip = system.as_deref().and_then(|s| s.parse::<Ipv4Addr>().ok());
    let cached = answer.is_none() && !tried.is_empty() && sys_ip.is_some() && cached_only(c);
    if cached {
        sys_ip = None;
    }
    let ev = json!({"servers": servers, "resolv_conf": resolv, "tried": tried, "answer": answer, "system_resolver": system, "cached_only": cached});
    // Programs can resolve: healthy, even when resolv.conf points elsewhere (VPN, local cache) than the
    // network's own servers. The connectivity check then goes to what the network's servers answered.
    if let Some(s) = sys_ip {
        c.resolved = answer.as_ref().map(|r| r[0]).or(Some(s));
        return vec![Finding::ok("dns.ok", Layer::Dns, "Website names can be looked up.", ev)];
    }
    dns_fallback(c, ip, &d, ev)
}

/// systemd-resolved keeps answering names it has cached while every DNS server is down (seen on the Jetson
/// lab): true when an uncached lookup through it fails.
fn cached_only(c: &mut Ctx) -> bool {
    resolv_conf_has_stub(&c.read("/etc/resolv.conf")) && c.run(&["resolvectl", "query", "-4", "--cache=no", "--legend=no", PROBE_HOST]).is_err()
}

fn resolv_conf_has_stub(text: &str) -> bool {
    text.lines().any(|l| l.split_whitespace().collect::<Vec<_>>() == ["nameserver", "127.0.0.53"])
}

/// Configured lookups failed: if public servers answer it's this computer's setting, otherwise it's upstream.
fn dns_fallback(c: &mut Ctx, ip: Ipv4Addr, d: &str, mut ev: Value) -> Vec<Finding> {
    let public = ["1.1.1.1", "8.8.8.8"].iter().find_map(|p| net::dns_a(p.parse().unwrap(), ip, Some(d), PROBE_HOST).ok().filter(|r| !r.is_empty()));
    ev["public_dns_works"] = json!(public.is_some());
    match public {
        Some(r) => {
            c.resolved = Some(r[0]);
            ev["manual"] = json!(super::fixes::manual_dns(c)); // servers the user set: the watcher only flags them
            let servers: Vec<Ipv4Addr> = serde_json::from_value(ev["servers"].clone()).unwrap_or_default();
            vec![Finding::bad(router::dns_cause(&servers, c.gateway), Layer::Dns, "The name lookup (DNS) servers do not answer.", ev)]
        }
        None => down(c, Finding::bad("internet.unreachable", Layer::Upstream, "The router is reachable but the internet behind it is not.", ev)),
    }
}

/// The router's MAC from the neighbour table (for its maker).
fn gateway_mac(c: &mut Ctx, g: Ipv4Addr, d: &str) -> Option<String> {
    let v = c.json(&["ip", "-j", "neigh", "show", "to", &g.to_string(), "dev", d]);
    v.as_array()?.iter().find_map(|n| n["lladdr"].as_str().map(String::from))
}

/// `internet.unreachable` after what the router says about it (an exact cause wins the walk).
fn down(c: &mut Ctx, f: Finding) -> Vec<Finding> {
    let (Some(ip), Some(g), Some(d)) = (c.ip, c.gateway, c.dev.clone()) else { return vec![f] };
    let mac = gateway_mac(c, g, &d);
    let mut out = router::down(&|t, p| net::socket(t, p, Some(ip), Some(&d)), g, mac);
    out.push(f);
    out
}

/// The `nmcli` fields `wifi_of` reads.
pub const WIFI_FIELDS: &str = "IN-USE,BSSID,SSID,CHAN,FREQ,SIGNAL";

/// This WiFi as NetworkManager last saw it (`WIFI_FIELDS` rows, no new scan); None when not on WiFi.
/// One access point radio sending several network names (OfficeWiFi, a guest network...) counts once in `nearby`: it is
/// one transmitter, not a crowd.
pub fn wifi_of(nmcli: &str) -> Option<router::Wifi> {
    let rows: Vec<Vec<String>> = nmcli.lines().map(nm_row).filter(|r| r.len() >= 6).collect();
    let num = |s: &str| s.trim().parse::<u32>().ok();
    // FREQ is "2437 MHz".
    let band = |s: &str| router::Band::of_mhz(num(s.trim_end_matches("MHz"))?);
    let bss = |r: &Vec<String>| {
        Some(router::Bss { channel: num(&r[3])?, band: band(&r[4]), signal: num(&r[5])?.min(100) as u8, bssid: router::mac_bytes(&r[1]), ssid: Some(r[2].clone()) })
    };
    let own = bss(rows.iter().find(|r| r[0] == "*")?)?;
    let nearby = router::radios(rows.iter().filter_map(bss).collect());
    Some(router::Wifi { signal: own.signal, channel: Some(own.channel), band: own.band, nearby, bssid: own.bssid, ssid: own.ssid })
}

/// The internet works: what may still slow it (weak or crowded WiFi, two routers in a row), and who the router is.
fn router_probe(c: &mut Ctx) -> Vec<Finding> {
    let (Some(ip), Some(g), Some(d)) = (c.ip, c.gateway, c.dev.clone()) else { return vec![] };
    let wifi = if c.wireless { wifi_of(&c.run(&["nmcli", "-t", "-f", WIFI_FIELDS, "device", "wifi", "list", "ifname", &d, "--rescan", "no"]).unwrap_or_default()) } else { None };
    let mac = gateway_mac(c, g, &d);
    router::quality(&|t, p| net::socket(t, p, Some(ip), Some(&d)), g, mac, wifi.as_ref(), c.speed.as_ref())
}

/// Only in a run the user started for it (`speed::ASK`): download speed and latency on the probed connection. The
/// walk gets here only when nothing before it failed, so the internet works.
fn speed(c: &mut Ctx) -> Vec<Finding> {
    let (Some(ip), Some(d)) = (c.ip, c.dev.clone()) else { return vec![] };
    if !c.answers.contains_key(crate::speed::ASK) {
        return vec![];
    }
    let m = crate::speed::measure(&|t, p| net::socket(t, p, Some(ip), Some(&d)));
    c.speed = m.as_ref().ok().cloned();
    vec![crate::speed::finding(&m)]
}

/// host:port reachable within 2s from the probed interface (loopback targets from anywhere).
fn reachable(hostport: &str, src: Option<Ipv4Addr>, dev: Option<&str>) -> bool {
    let Ok(addrs) = hostport.to_socket_addrs() else { return false };
    addrs
        .filter_map(|a| match a {
            std::net::SocketAddr::V4(v4) => Some(v4),
            _ => None,
        })
        .any(|a: SocketAddrV4| {
            let local = a.ip().is_loopback();
            net::tcp(a, src.filter(|_| !local), dev.filter(|_| !local), Duration::from_secs(2)).is_ok()
        })
}

fn proxy(c: &mut Ctx) -> Vec<Finding> {
    // As root (sudo, the service) our own environment is not the user's session: under sudo, pam_env copies
    // /etc/environment into it, so it would still show a proxy the fix just turned off in that file.
    let env: Vec<&str> = if c.admin { vec![] } else { PROXY_VARS.to_vec() };
    let mut found: Vec<(String, String, String)> = env.iter().filter_map(|k| Some(("environment".into(), k.to_string(), std::env::var(k).ok().filter(|v| !v.is_empty())?))).collect();
    found.extend(env_file_proxies(&c.read("/etc/environment")).into_iter().map(|(k, v)| ("/etc/environment".into(), k, v)));
    let dev = c.dev.clone();
    let dead: Vec<Value> = found
        .iter()
        .filter(|(_, _, v)| proxy_hostport(v).is_some_and(|hp| !reachable(&hp, c.ip, dev.as_deref())))
        .map(|(src, k, v)| json!({"source": src, "var": k, "value": v}))
        .collect();
    if dead.is_empty() {
        vec![Finding::ok("proxy.ok", Layer::Local, "No broken proxy is set.", json!({"proxies": found.len()}))]
    } else {
        c.bad = json!(dead);
        vec![Finding::bad("proxy.dead", Layer::Local, "Web browsing is sent through a proxy that does not work.", json!({"proxies": dead}))]
    }
}

pub const HOSTS: &str = "/etc/hosts";

fn hosts(c: &mut Ctx) -> Vec<Finding> {
    let text = c.read(HOSTS);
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
    match net::http_get_head(target, ip, c.dev.as_deref(), PROBE_HOST, "/connecttest.txt") {
        Ok((_, body)) if body.contains("Microsoft Connect Test") => works(c, json!({"via": target, "iface": c.dev})),
        Ok((head, _)) => vec![portal(&head)],
        Err(e) => down(c, Finding::bad("internet.unreachable", l, "The internet does not answer.", json!({"error": e}))),
    }
}

/// Our check passed (`ev`): the internet works, and what NetworkManager's own check says about it.
fn works(c: &mut Ctx, ev: Value) -> Vec<Finding> {
    let mut out = vec![Finding::ok("internet.ok", Layer::Upstream, "The internet works.", ev)];
    out.extend(nm_check(c));
    out
}

/// The check address answered with something else: a sign-in page, at the address it redirects to when it says one.
fn portal(head: &str) -> Finding {
    let (l, status) = (Layer::Upstream, head.lines().next().unwrap_or(""));
    match net::redirect(head) {
        Some(url) => Finding::bad("internet.captive_portal_url", l, "This network wants you to sign in on a web page first.", json!({"status": status, "portal_url": url})),
        None => Finding::bad("internet.captive_portal", l, "This network wants you to sign in on a web page first.", json!({"status": status})),
    }
}

/// Our own check passed, but NetworkManager's (the "?" on GNOME's network icon) says limited or portal: this network
/// blocks its check address. Its last known state (`check` would start a new one).
fn nm_check(c: &mut Ctx) -> Vec<Finding> {
    if c.manager != Manager::NetworkManager {
        return vec![];
    }
    let state = c.run(&["nmcli", "-t", "networking", "connectivity"]).unwrap_or_default();
    let state = state.trim();
    if !matches!(state, "limited" | "portal") {
        return vec![];
    }
    vec![Finding::bad("internet.nm_check_blocked", Layer::Upstream, "The system's own internet check is blocked on this network.", json!({"connectivity": state}))]
}

#[cfg(test)]
mod tests {
    use super::super::tests::Fake;
    use super::*;

    #[test]
    fn nmcli_terse_parsing() {
        assert_eq!(nm_row(r"Cafe\: 2G:yes:wlan0"), ["Cafe: 2G", "yes", "wlan0"]);
        assert_eq!(nm_row(r"a\\b::"), [r"a\b", "", ""]);
        let f = nm_fields("GENERAL.STATE:100 (connected)\nIP4.DNS[1]:1.1.1.1\nIP4.DNS[2]:1.0.0.1\nIP6.ADDRESS[1]:fe80::1/64\n");
        assert_eq!(nm_state(&nm_first(&f, "GENERAL.STATE")), 100);
        assert_eq!(f["IP4.DNS"], ["1.1.1.1", "1.0.0.1"]);
        assert_eq!(nm_first(&f, "IP6.ADDRESS"), "fe80::1/64", "multiline values are not escaped");
        assert_eq!(nm_state("garbage"), 0);
    }

    #[test]
    fn systemctl_show_blocks() {
        let b = unit_blocks("LoadState=loaded\nActiveState=active\nUnitFileState=enabled\n\nLoadState=not-found\nActiveState=inactive\nUnitFileState=\n");
        assert_eq!(b[0]["ActiveState"], "active");
        assert_eq!(b[1]["LoadState"], "not-found");
        assert_eq!(b[1]["UnitFileState"], "");
    }

    #[test]
    fn ip_json_parsing() {
        let a: Value = serde_json::from_str(r#"[{"ifname":"wlan0","addr_info":[{"family":"inet","local":"169.254.3.4","prefixlen":16},{"family":"inet","local":"10.20.228.10","prefixlen":20},{"family":"inet6","local":"fe80::1","prefixlen":64}]}]"#).unwrap();
        let v = v4_addrs(&a);
        assert_eq!(v.len(), 2);
        assert_eq!(usable(&v), Some(("10.20.228.10".parse().unwrap(), 20)));
        assert_eq!(usable(&v[..1]), None, "link-local only = no DHCP answer");
        let r: Value = serde_json::from_str(r#"[{"dst":"default","gateway":"10.0.0.9","dev":"wlan0","metric":700},{"dst":"default","gateway":"10.20.224.1","dev":"wlan0","metric":600}]"#).unwrap();
        assert_eq!(default_gateway(&r), Some("10.20.224.1".parse().unwrap()));
        assert_eq!(default_gateway(&Value::Null), None);
        assert!(neigh_ok(&serde_json::from_str(r#"[{"dst":"10.0.0.1","lladdr":"00:09:0f:00:00:01","state":["STALE"]}]"#).unwrap()));
        assert!(!neigh_ok(&serde_json::from_str(r#"[{"dst":"10.0.0.1","state":["FAILED"]}]"#).unwrap()));
        assert!(!neigh_ok(&serde_json::from_str(r#"[{"dst":"10.0.0.1","lladdr":"00:00:00:00:00:01","state":["INCOMPLETE"]}]"#).unwrap()));
    }

    #[test]
    fn route_hijacks() {
        let r: Value = serde_json::from_str(
            r#"[{"dst":"default","gateway":"10.0.0.1","dev":"wlan0"},{"dst":"0.0.0.0/1","gateway":"10.0.0.66","dev":"wlan0"},
            {"dst":"128.0.0.0/1","dev":"tun0"},{"type":"blackhole","dst":"8.0.0.0/7"},{"dst":"224.0.0.0/4","dev":"wlan0"},
            {"dst":"10.0.0.0/8","dev":"wlan0"}]"#,
        )
        .unwrap();
        let h: Vec<String> = hijacks(&r, "wlan0").iter().map(|x| x["dst"].as_str().unwrap().to_string()).collect();
        assert_eq!(h, ["0.0.0.0/1", "8.0.0.0/7"], "a VPN's /1 on tun0 is not ours to judge");
    }

    #[test]
    fn nft_ruleset_blocks() {
        let v: Value = serde_json::from_str(
            r#"{"nftables":[{"metainfo":{"json_schema_version":1}},
            {"table":{"family":"inet","name":"filter","handle":1}},
            {"chain":{"family":"inet","table":"filter","name":"output","handle":2,"type":"filter","hook":"output","prio":0,"policy":"accept"}},
            {"chain":{"family":"inet","table":"filter","name":"input","handle":3,"type":"filter","hook":"input","prio":0,"policy":"drop"}},
            {"rule":{"family":"inet","table":"filter","chain":"output","handle":7,"expr":[{"match":{"op":"==","left":{"meta":{"key":"oifname"}},"right":"wlan0"}},{"counter":{"packets":0,"bytes":0}},{"drop":null}]}},
            {"rule":{"family":"inet","table":"filter","chain":"output","handle":8,"expr":[{"match":{"op":"==","left":{"meta":{"key":"oifname"}},"right":"eth0"}},{"drop":null}]}},
            {"rule":{"family":"inet","table":"filter","chain":"output","handle":9,"expr":[{"match":{"op":"==","left":{"payload":{"protocol":"tcp","field":"dport"}},"right":25}},{"reject":null}]}},
            {"rule":{"family":"inet","table":"filter","chain":"input","handle":10,"expr":[{"drop":null}]}}]}"#,
        )
        .unwrap();
        let b = nft_blocks(&v, "wlan0");
        assert_eq!(b.len(), 1, "{b:?}");
        assert_eq!(b[0]["nft_rule"]["handle"], 7);
        let mut v2 = v.clone();
        v2["nftables"][2]["chain"]["policy"] = json!("drop");
        assert_eq!(nft_blocks(&v2, "wlan0")[0]["nft_chain"]["name"], "output");
        assert!(nft_blocks(&Value::Null, "wlan0").is_empty());
    }

    #[test]
    fn iptables_blocks_only_broad_rules() {
        let t = "-P OUTPUT ACCEPT\n-A OUTPUT -o wlan0 -j DROP\n-A OUTPUT -j REJECT --reject-with icmp-port-unreachable\n-A OUTPUT -p tcp -m tcp --dport 25 -j DROP\n-A OUTPUT -o eth0 -j DROP\n-A OUTPUT -j ufw-before-output\n";
        let b: Vec<String> = iptables_blocks(t, "wlan0").iter().map(|x| x["iptables_rule"].as_str().unwrap().to_string()).collect();
        assert_eq!(b, ["-A OUTPUT -o wlan0 -j DROP", "-A OUTPUT -j REJECT --reject-with icmp-port-unreachable"]);
        assert_eq!(iptables_blocks("-P OUTPUT DROP\n", "wlan0"), [json!({"iptables_policy": "DROP"})]);
    }

    #[test]
    fn resolv_and_proxy_files() {
        assert_eq!(resolv_conf_servers("# x\nnameserver 127.0.0.53\nnameserver 100.100.100.100\nnameserver fd7a::53\nsearch lan\n"), ["100.100.100.100".parse::<Ipv4Addr>().unwrap()]);
        let p = env_file_proxies("PATH=\"/usr/bin\"\nhttp_proxy=\"http://10.0.0.9:3128/\"\nexport HTTPS_PROXY='p:8080'\nno_proxy=localhost\nftp_proxy=x\n");
        assert_eq!(p, [("http_proxy".to_string(), "http://10.0.0.9:3128/".to_string()), ("HTTPS_PROXY".to_string(), "p:8080".to_string())]);
        assert_eq!(proxy_hostport("http://10.0.0.9:3128/").unwrap(), "10.0.0.9:3128");
        assert_eq!(proxy_hostport("p:8080").unwrap(), "p:8080");
        assert_eq!(proxy_hostport("proxy").unwrap(), "proxy:80");
    }

    #[test]
    fn rfkill_soft_hard_and_nm_switch() {
        let f = Fake::new("rf");
        f.file("/sys/class/rfkill/rfkill0/type", "bluetooth\n").file("/sys/class/rfkill/rfkill0/soft", "1\n").file("/sys/class/rfkill/rfkill0/hard", "0\n");
        f.file("/sys/class/rfkill/rfkill1/type", "wlan\n").file("/sys/class/rfkill/rfkill1/soft", "0\n").file("/sys/class/rfkill/rfkill1/hard", "0\n");
        f.on("nmcli -t -f WIFI general", Ok("enabled\n"));
        let mut c = f.ctx();
        c.wireless = true;
        assert_eq!(radio(&mut c)[0].id, "wlan.radio_on", "a blocked Bluetooth radio is not WiFi");
        f.file("/sys/class/rfkill/rfkill1/soft", "1\n");
        assert_eq!(radio(&mut c)[0].id, "wlan.radio_off");
        assert_eq!(c.bad["rfkill"], json!(["rfkill1"]));
        f.file("/sys/class/rfkill/rfkill1/soft", "0\n").on("nmcli -t -f WIFI general", Ok("disabled\n"));
        assert_eq!(radio(&mut c)[0].id, "wlan.radio_off");
        f.file("/sys/class/rfkill/rfkill1/hard", "1\n");
        assert_eq!(radio(&mut c)[0].id, "wlan.radio_hw_off");
    }

    #[test]
    fn manager_detection() {
        let f = Fake::new("mgr");
        let show = "systemctl show -p LoadState,ActiveState,UnitFileState NetworkManager.service systemd-networkd.service";
        let blocks = |nm: &str, nd: &str| format!("LoadState=loaded\nActiveState={nm}\nUnitFileState=enabled\n\nLoadState=loaded\nActiveState={nd}\nUnitFileState=disabled\n");
        f.on(show, Ok(&blocks("active", "inactive")));
        let mut c = f.ctx();
        assert!(manager(&mut c)[0].ok);
        assert_eq!(c.manager, Manager::NetworkManager);
        f.on(show, Ok(&blocks("inactive", "active")));
        manager(&mut c);
        assert_eq!(c.manager, Manager::Networkd);
        f.on(show, Ok(&blocks("inactive", "inactive")));
        c.manager = Manager::Other;
        assert_eq!(manager(&mut c)[0].id, "net.manager_stopped");
        assert_eq!(c.bad["enabled"], "enabled");
        f.on(show, Ok("LoadState=not-found\nActiveState=inactive\n\nLoadState=loaded\nActiveState=inactive\n"));
        assert!(manager(&mut c)[0].ok, "dhcpcd/ifupdown systems: not ours to start");
    }

    #[test]
    fn link_down_unmanaged_and_cable() {
        let f = Fake::new("link");
        f.on("ip -j link show dev eth0", Ok(r#"[{"ifname":"eth0","flags":["BROADCAST","MULTICAST"],"operstate":"DOWN"}]"#));
        let mut c = f.ctx();
        c.dev = Some("eth0".into());
        assert_eq!(link(&mut c)[0].id, "adapter.disabled");
        f.on("ip -j link show dev eth0", Ok(r#"[{"ifname":"eth0","flags":["UP","LOWER_UP"],"operstate":"UP"}]"#));
        f.on("nmcli -t -f GENERAL.STATE,GENERAL.CONNECTION device show eth0", Ok("GENERAL.STATE:10 (unmanaged)\nGENERAL.CONNECTION:\n"));
        c.manager = Manager::NetworkManager;
        assert_eq!(link(&mut c)[0].id, "net.unmanaged");
        f.on("nmcli -t -f GENERAL.STATE,GENERAL.CONNECTION device show eth0", Ok("GENERAL.STATE:100 (connected)\nGENERAL.CONNECTION:Wired connection 1\n"));
        f.file("/sys/class/net/eth0/carrier", "0\n");
        assert_eq!(link(&mut c)[0].id, "link.no_carrier");
        assert_eq!(c.conn.as_deref(), Some("Wired connection 1"));
        f.file("/sys/class/net/eth0/carrier", "1\n");
        assert!(link(&mut c)[0].ok);
    }

    #[test]
    fn wifi_association_states() {
        let f = Fake::new("assoc");
        let dev = "nmcli -t -f GENERAL.STATE,GENERAL.CONNECTION device show wlan0";
        f.on(dev, Ok("GENERAL.STATE:30 (disconnected)\nGENERAL.CONNECTION:\n"))
            .on("nmcli -t -f NAME,TYPE,AUTOCONNECT connection show", Ok("Home:802-11-wireless:no\nWired connection 1:802-3-ethernet:yes\nOther:802-11-wireless:yes\n"))
            .on("nmcli -t -f 802-11-wireless.ssid,connection.interface-name connection show id Home", Ok("802-11-wireless.ssid:HomeNet\nconnection.interface-name:\n"))
            .on("nmcli -t -f 802-11-wireless.ssid,connection.interface-name connection show id Other", Ok("802-11-wireless.ssid:Office\nconnection.interface-name:wlan1\n"))
            .on("nmcli -t -f SSID,SIGNAL,SECURITY device wifi list ifname wlan0 --rescan no", Ok("Cafe:80:\nHomeNet:51:WPA2\n"));
        let mut c = f.ctx();
        (c.dev, c.wireless, c.manager) = (Some("wlan0".into()), true, Manager::NetworkManager);
        let r = connection(&mut c);
        assert_eq!(r[0].id, "wlan.autoconnect_off");
        assert_eq!((c.conn.as_deref(), c.target.as_ref().map(|t| t.secured)), (Some("Home"), Some(true)));
        assert_eq!(r[0].evidence["profiles"].as_array().unwrap().len(), 1, "profile locked to wlan1 ignored");
        f.on("nmcli -t -f NAME,TYPE,AUTOCONNECT connection show", Ok("Home:802-11-wireless:yes\n"));
        assert_eq!(connection(&mut c)[0].id, "wlan.not_connected");
        f.on("nmcli -t -f SSID,SIGNAL,SECURITY device wifi list ifname wlan0 --rescan no", Ok("Cafe:80:\n"));
        assert_eq!(connection(&mut c)[0].id, "wlan.ssid_absent");
        f.on("nmcli -t -f NAME,TYPE,AUTOCONNECT connection show", Ok(""));
        assert_eq!(connection(&mut c)[0].id, "wlan.no_profile");
        assert_eq!(c.target, None, "an unknown open network is never picked");
        // Strongest secured network gets the password question, unless an earlier report shows where we were.
        f.on("nmcli -t -f SSID,SIGNAL,SECURITY device wifi list ifname wlan0 --rescan no", Ok("Cafe:80:\nOfficeWiFi:70:WPA2\nGuestWiFi:60:\n"));
        connection(&mut c);
        assert_eq!(c.target, Some(Net { ssid: "OfficeWiFi".into(), secured: true }));
        let mut r = crate::failed_report("internet", "x");
        r.findings = vec![Finding::ok("wlan.connected", Layer::Association, "Connected to WiFi.", json!({"connection": "GuestWiFi", "ssid": "GuestWiFi"}))];
        crate::save_report(&c.data.join("reports"), &r).unwrap();
        let r = connection(&mut c);
        assert_eq!(c.target, Some(Net { ssid: "GuestWiFi".into(), secured: false }));
        assert_eq!(r[0].evidence["last_ssid"], "GuestWiFi");
        f.on(dev, Ok("GENERAL.STATE:100 (connected)\nGENERAL.CONNECTION:Home\n"))
            .on("nmcli -t -f 802-11-wireless.ssid connection show id Home", Ok("802-11-wireless.ssid:HomeNet\n"));
        let r = connection(&mut c);
        assert!(r[0].ok);
        assert_eq!(r[0].evidence["ssid"], "HomeNet");
    }

    #[test]
    fn wired_port_idle_with_saved_profile() {
        let f = Fake::new("wired");
        let dev = "nmcli -t -f GENERAL.STATE,GENERAL.CONNECTION device show eno1";
        f.on(dev, Ok("GENERAL.STATE:30 (disconnected)\nGENERAL.CONNECTION:\n"))
            .on("nmcli -t -f NAME,TYPE,AUTOCONNECT connection show", Ok("Home:802-11-wireless:yes\nOther port:802-3-ethernet:yes\nWired connection 1:802-3-ethernet:no\n"))
            .on("nmcli -t -f connection.interface-name connection show id Other port", Ok("connection.interface-name:eth9\n"))
            .on("nmcli -t -f connection.interface-name connection show id Wired connection 1", Ok("connection.interface-name:eno1\n"));
        let mut c = f.ctx();
        (c.dev, c.wireless, c.manager) = (Some("eno1".into()), false, Manager::NetworkManager);
        assert_eq!(connection(&mut c)[0].id, "net.autoconnect_off");
        assert_eq!(c.conn.as_deref(), Some("Wired connection 1"), "the profile locked to another port is not ours");
        f.on("nmcli -t -f NAME,TYPE,AUTOCONNECT connection show", Ok("Wired connection 1:802-3-ethernet:yes\n"));
        assert_eq!(connection(&mut c)[0].id, "net.not_connected");
        // No saved profile, or the port is in use / has no cable: not this probe's call.
        f.on("nmcli -t -f NAME,TYPE,AUTOCONNECT connection show", Ok(""));
        assert!(connection(&mut c).is_empty());
        f.on(dev, Ok("GENERAL.STATE:20 (unavailable)\nGENERAL.CONNECTION:\n"));
        assert!(connection(&mut c).is_empty());
    }

    #[test]
    fn ip_config_dhcp_static_and_ok() {
        let f = Fake::new("ip");
        let addr = "ip -j -4 addr show dev wlan0";
        f.on("nmcli -t -f ipv4.method connection show id Home", Ok("ipv4.method:auto\n"))
            .on(addr, Ok(r#"[{"addr_info":[{"family":"inet","local":"169.254.9.9","prefixlen":16}]}]"#))
            .on("ip -j -4 route show default dev wlan0", Ok("[]"));
        let mut c = f.ctx();
        (c.dev, c.manager, c.conn) = (Some("wlan0".into()), Manager::NetworkManager, Some("Home".into()));
        assert_eq!(ip_config(&mut c)[0].id, "ip.dhcp_failed");
        f.on("nmcli -t -f ipv4.method connection show id Home", Ok("ipv4.method:manual\n"))
            .on(addr, Ok(r#"[{"addr_info":[{"family":"inet","local":"10.9.9.9","prefixlen":24}]}]"#))
            .on("ip -j -4 route show default dev wlan0", Ok(r#"[{"dst":"default","gateway":"192.168.1.1","dev":"wlan0"}]"#));
        assert_eq!(ip_config(&mut c)[0].id, "ip.static_bad", "gateway outside the fixed subnet");
        f.on("nmcli -t -f ipv4.method connection show id Home", Ok("ipv4.method:auto\n"))
            .on(addr, Ok(r#"[{"addr_info":[{"family":"inet","local":"192.168.1.20","prefixlen":24}]}]"#));
        assert!(ip_config(&mut c)[0].ok);
        assert_eq!((c.ip, c.gateway), (Some("192.168.1.20".parse().unwrap()), Some("192.168.1.1".parse().unwrap())));
        // The Pi's eth0: fixed address, no router, internet via wlan0 -> local-only, left alone.
        let mut c = f.ctx();
        (c.dev, c.manager, c.conn) = (Some("eth0".into()), Manager::NetworkManager, Some("Wired".into()));
        f.on("nmcli -t -f ipv4.method connection show id Wired", Ok("ipv4.method:manual\n"))
            .on("ip -j -4 addr show dev eth0", Ok(r#"[{"addr_info":[{"family":"inet","local":"192.168.1.50","prefixlen":24}]}]"#))
            .on("ip -j -4 route show default dev eth0", Ok("[]"))
            .on("ip -j -4 route show default", Ok(r#"[{"dst":"default","gateway":"10.0.0.1","dev":"wlan0"}]"#));
        let r = ip_config(&mut c);
        assert_eq!((r[0].id.as_str(), r[0].ok, c.ip), ("ip.local_only", true, None));
        // Same, but nothing else reaches the internet: the fixed setup is the fault.
        f.on("ip -j -4 route show default", Ok("[]"));
        assert_eq!(ip_config(&mut c)[0].id, "ip.static_bad");
    }

    #[test]
    fn gateway_ping_then_arp() {
        let f = Fake::new("gw");
        f.on("ip -j neigh show to 10.0.0.1 dev wlan0", Ok(r#"[{"dst":"10.0.0.1","lladdr":"aa:bb:cc:dd:ee:ff","state":["REACHABLE"]}]"#));
        let mut c = f.ctx();
        (c.dev, c.ip, c.gateway) = (Some("wlan0".into()), Some("10.0.0.5".parse().unwrap()), Some("10.0.0.1".parse().unwrap()));
        assert!(gateway(&mut c)[0].ok, "router ignoring ping but answering ARP");
        f.on("ip -j neigh show to 10.0.0.1 dev wlan0", Ok(r#"[{"dst":"10.0.0.1","state":["FAILED"]}]"#));
        assert_eq!(gateway(&mut c)[0].id, "ip.gateway_unreachable");
        assert!(f.calls().contains(&"ping -n -c 3 -i 0.2 -W 2 -I wlan0 10.0.0.1".to_string()));
        // Fixed address whose router never answers: the fixed setting is wrong (seen on the Jetson lab).
        (c.manager, c.conn) = (Manager::NetworkManager, Some("Home".into()));
        f.on("nmcli -t -f ipv4.method connection show id Home", Ok("ipv4.method:manual\n"));
        assert_eq!(gateway(&mut c)[0].id, "ip.static_bad");
        f.on("nmcli -t -f ipv4.method connection show id Home", Ok("ipv4.method:auto\n"));
        assert_eq!(gateway(&mut c)[0].id, "ip.gateway_unreachable");
    }

    #[test]
    fn firewall_needs_admin_and_falls_back_to_iptables() {
        let f = Fake::new("fwp");
        let mut c = f.ctx();
        c.dev = Some("wlan0".into());
        c.admin = false;
        let r = firewall(&mut c);
        assert!(r[0].ok && r[0].evidence["needs_admin"] == true);
        assert!(f.calls().is_empty(), "no root-only tool is even tried");
        c.admin = true;
        f.on("iptables -S OUTPUT", Ok("-P OUTPUT DROP\n"));
        assert_eq!(firewall(&mut c)[0].id, "fw.outbound_block");
        // nft present and clean, but legacy iptables (invisible to nft) drops WiFi: still found.
        f.on("nft -j list ruleset", Ok(r#"{"nftables":[]}"#)).on("iptables -S OUTPUT", Ok("-P OUTPUT ACCEPT\n-A OUTPUT -o wlan0 -j DROP\n"));
        f.on("iptables -V", Ok("iptables v1.8.7 (nf_tables)\n"));
        assert!(firewall(&mut c)[0].ok, "iptables-nft rules already show in the nft ruleset");
        f.on("iptables -V", Ok("iptables v1.8.7 (legacy)\n"));
        let r = firewall(&mut c);
        assert_eq!(r[0].id, "fw.outbound_block");
        assert_eq!(c.bad, json!([{"iptables_rule": "-A OUTPUT -o wlan0 -j DROP"}]));
    }

    #[test]
    fn device_missing_vs_unbound_driver() {
        let f = Fake::new("dev");
        f.on("ip -j -4 route show default", Ok("[]"));
        let mut c = f.ctx();
        assert_eq!(device(&mut c)[0].id, "device.missing");
        f.file("/sys/bus/pci/devices/0000:01:00.0/class", "0x028000\n").file("/sys/bus/pci/devices/0000:01:00.0/modalias", "pci:v00008086d00002723\n");
        assert_eq!(device(&mut c)[0].id, "device.no_driver");
        assert_eq!(c.bad, json!(["pci:v00008086d00002723"]));
        f.file("/sys/class/net/wlan0/device/x", "").file("/sys/class/net/wlan0/wireless/x", "");
        let r = device(&mut c);
        assert!(r[0].ok && c.wireless);
    }

    #[test]
    fn resolved_cache_is_not_a_working_dns() {
        let f = Fake::new("cache");
        f.file("/etc/resolv.conf", "# generated\nnameserver 127.0.0.53\nsearch lan\n");
        let q = "resolvectl query -4 --cache=no --legend=no www.msftconnecttest.com";
        f.on(q, Err("exit 1: resolve call failed: Connection timed out"));
        let mut c = f.ctx();
        assert!(cached_only(&mut c));
        f.on(q, Ok("www.msftconnecttest.com: 2.23.231.161 -- link: wlan0\n"));
        assert!(!cached_only(&mut c));
        f.file("/etc/resolv.conf", "nameserver 192.168.1.1\n");
        let n = f.calls().len();
        assert!(!cached_only(&mut c), "not systemd-resolved: the system answer stands");
        assert_eq!(f.calls().len(), n, "and resolvectl is not even asked");
    }

    #[test]
    fn hosts_probe_reads_etc_hosts() {
        let f = Fake::new("hp");
        f.file("/etc/hosts", "127.0.0.1 localhost\n0.0.0.0 google.com\n");
        let mut c = f.ctx();
        assert_eq!(hosts(&mut c)[0].id, "dns.hosts_hijack");
    }

    #[test]
    fn nm_check_asks_network_manager_only() {
        let f = Fake::new("nmcheck");
        let q = "nmcli -t networking connectivity";
        f.on(q, Ok("limited\n"));
        let mut c = f.ctx();
        assert!(nm_check(&mut c).is_empty());
        assert!(f.calls().is_empty(), "no NetworkManager: nmcli is not asked");
        c.manager = Manager::NetworkManager;
        let found = nm_check(&mut c);
        assert_eq!((found[0].id.as_str(), found[0].ok, &found[0].evidence), ("internet.nm_check_blocked", false, &json!({"connectivity": "limited"})));
        f.on(q, Ok("portal\n"));
        assert_eq!(nm_check(&mut c)[0].evidence["connectivity"], "portal");
        for out in [Ok("full\n"), Ok("unknown\n"), Ok("none\n"), Err("exit 8: NetworkManager is not running")] {
            f.on(q, out);
            assert!(nm_check(&mut c).is_empty(), "{out:?}");
        }
    }

    /// GNOME's "?" on the network icon while the internet works: a note under the healthy result, never the cause.
    #[test]
    fn blocked_nm_check_is_a_note_not_a_fault() {
        use crate::engine::Engine;
        let rules = super::super::rules();
        let probes = [Probe { name: "internet", description: "", run: |c| works(c, json!({})) }];
        let eng = Engine { rules: &rules, probes: &probes, fixes: super::super::fixes::FIXES };
        let f = Fake::new("nmnote");
        f.on("nmcli -t networking connectivity", Ok("limited\n"));
        let mut c = f.ctx();
        c.manager = Manager::NetworkManager;
        let rule = rules.find("internet.nm_check_blocked").unwrap();
        let note = [vec![rule.problem.clone()], rule.steps.clone()].concat();
        let r = eng.report_diagnosis(&mut c, "r1", &mut |_, _| {});
        assert_eq!((r.status, r.root_cause.as_deref(), r.summary.as_str()), (crate::Status::Healthy, None, rules.healthy.as_str()));
        assert_eq!(r.tips, [note.clone(), rules.healthy_tips.clone()].concat());
        let r = eng.fix(&mut c, "r2", &mut crate::journal::Journal::new("r2", None), &mut |_, _| {});
        assert_eq!((r.status, r.actions.len(), r.tips[..note.len()].to_vec()), (crate::Status::Healthy, 0, note));
        assert_eq!(eng.cause(&mut c).map(|r| r.id), None, "the watcher flags nothing");
        f.on("nmcli -t networking connectivity", Ok("full\n"));
        assert_eq!(eng.report_diagnosis(&mut c, "r3", &mut |_, _| {}).tips, rules.healthy_tips);
    }

    #[test]
    fn portal_address_from_a_redirect() {
        let rules = super::super::rules();
        let f = portal("HTTP/1.1 302 Found\r\nLocation: http://login.hotel.example/?ap=3\r\nContent-Length: 0");
        assert_eq!((f.id.as_str(), &f.evidence), ("internet.captive_portal_url", &json!({"status": "HTTP/1.1 302 Found", "portal_url": "http://login.hotel.example/?ap=3"})));
        let r = rules.find(&f.id).unwrap().filled(&f.evidence);
        assert_eq!(r.steps[1], "If no page appears, type this address in the browser: http://login.hotel.example/?ap=3");
        assert_eq!(crate::i18n::tr(&r.steps[1], "it"), "Se non compare nessuna pagina, scrivi questo indirizzo nel browser: http://login.hotel.example/?ap=3");
        // A sign-in page in place of the check page: no address known, and no step asks for one.
        let f = portal("HTTP/1.1 200 OK\r\nContent-Type: text/html");
        assert_eq!((f.id.as_str(), &f.evidence), ("internet.captive_portal", &json!({"status": "HTTP/1.1 200 OK"})));
        assert!(rules.find(&f.id).unwrap().steps.iter().all(|s| !s.contains('{')));
    }

    #[test]
    fn wifi_from_nmcli() {
        let pairs = |w: &router::Wifi| w.nearby.iter().map(|b| (b.channel, b.signal)).collect::<Vec<_>>();
        // A home on 2.4 GHz: the router (BB..01) also sends "Home-5G" from BB..02; a neighbour's name has a colon.
        let home = "\
 :AA\\:00\\:00\\:00\\:00\\:01:Flat 3\\: guest:1:2412 MHz:30
*:BB\\:00\\:00\\:00\\:00\\:01:Home:6:2437 MHz:72
 :CC\\:00\\:00\\:00\\:00\\:01:Cafe:6:2437 MHz:55
 :BB\\:00\\:00\\:00\\:00\\:02:Home-5G:36:5180 MHz:61
 :DD\\:00\\:00\\:00\\:00\\:01:Next door:149:5745 MHz:80
";
        let w = wifi_of(home).unwrap();
        assert_eq!((w.signal, w.channel, w.band, w.ssid.as_deref()), (72, Some(6), Some(router::Band::G2), Some("Home")));
        assert_eq!(pairs(&w), [(1, 30), (6, 72), (6, 55), (36, 61), (149, 80)]);
        assert_eq!(w.nearby[0].ssid.as_deref(), Some("Flat 3: guest"));
        assert_eq!((router::wifi_cause(&w, false), router::wifi_cause(&w, true)), (None, Some("wlan.use_5ghz")), "uncrowded: only when slow");
        assert_eq!(router::seen(&w).faster.and_then(|f| f.name).as_deref(), Some("Home-5G"));
        assert_eq!(wifi_of(" :AA\\:00\\:00\\:00\\:00\\:01:X:1:2412 MHz:30\n"), None, "not connected to any");
        // The Jetson's office: one Aruba radio sends four names on channel 40 (and four more on 52): one radio each.
        // Its own line recorded 2026-12-10 (nmcli -t -f IN-USE,BSSID,SSID,CHAN,FREQ,SIGNAL device wifi list --rescan no).
        let nm = "\
 :34\\:FC\\:B9\\:00\\:00\\:10:OfficeWiFi:40:5200 MHz:67
 :34\\:FC\\:B9\\:00\\:00\\:11:guest:40:5200 MHz:65
*:34\\:FC\\:B9\\:00\\:00\\:12:GuestWiFi:40:5200 MHz:67
 :34\\:FC\\:B9\\:00\\:00\\:13:staff:40:5200 MHz:64
 :34\\:FC\\:B9\\:00\\:00\\:33:OfficeWiFi:52:5260 MHz:47
 :34\\:fc\\:b9\\:00\\:00\\:32:guest:52:5260 MHz:47
 :70\\:3A\\:0E\\:11\\:22\\:30:lab:40:5200 MHz:60
";
        let w = wifi_of(nm).unwrap();
        assert_eq!((w.signal, w.channel, w.band), (67, Some(40), Some(router::Band::G5)));
        assert_eq!(pairs(&w), [(40, 67), (52, 47), (40, 60)]);
        assert_eq!(router::wifi_cause(&w, true), None, "two radios on channel 40, not four; already on 5 GHz");
        assert_eq!(wifi_of(""), None);
    }
}
