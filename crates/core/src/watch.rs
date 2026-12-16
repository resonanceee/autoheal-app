//! Watch mode (issue #45): "it comes and goes". One check sees nothing when the drop is over, so this samples the
//! connection every 5 s for up to an hour, in the service (it outlives the window), and says what dropped: the Wi-Fi,
//! the router (hangs, or restarted itself), the router's internet line, or only name lookups. Read-only, no password:
//! the Wi-Fi link as the OS reports it, TCP to the router and to two public addresses, one DNS lookup, and the
//! router's UPnP IGD status (`router::Query`) when it shares one. The result is a report in History with a timeline
//! and, for the router and line cases, what to tell the provider. Rules only: the classifier decides, no model.

use crate::router::{self, Device, Query};
use crate::{Finding, Layer, Report, Status};
use serde::Serialize;
use serde_json::{Value, json};
use std::net::{Ipv4Addr, SocketAddrV4};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// One sample every 5 s, for at most an hour; two drops seen are enough to say what drops.
pub const EVERY: Duration = Duration::from_secs(5);
pub const LONGEST: Duration = Duration::from_secs(60 * 60);
pub const ENOUGH: usize = 2;
/// The question that starts it (the agent's `watch_connection` offer).
pub const OFFER: &str = "Shall I watch the connection for a while? Leave the computer on, I'll tell you what drops.";
/// A link gone this long right after a good signal is the router's radio going off (a restart), not a weak Wi-Fi.
const GONE: u64 = 40;
/// A gap between samples longer than this is the computer asleep, not a drop.
const ASLEEP: u64 = 30;
/// A router restart this soon after its line dropped is the same trouble: it loses the line, then restarts.
const SAME_TROUBLE: u64 = 600;
const PUBLIC: [SocketAddrV4; 2] = [SocketAddrV4::new(Ipv4Addr::new(1, 1, 1, 1), 443), SocketAddrV4::new(Ipv4Addr::new(8, 8, 8, 8), 443)];

/// The Wi-Fi link as the OS reports it. Signal: 0-100 % (Windows' scale), RSSI and noise in dBm where the OS gives them.
#[derive(Serialize, Debug, Default, Clone, PartialEq)]
pub struct Link {
    pub associated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub signal: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rssi: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub noise: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tx_mbps: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub channel: Option<u32>,
    /// Never in reports: it locates the home.
    #[serde(skip)]
    pub bssid: Option<[u8; 6]>,
}

impl Link {
    fn weak(&self) -> bool {
        self.signal.is_some_and(|s| s < 40) || self.rssi.is_some_and(|r| r < -80)
    }
    fn strong(&self) -> bool {
        self.signal.is_some_and(|s| s >= 50) || self.rssi.is_some_and(|r| r >= -75)
    }
}

/// What the router's UPnP IGD says right now.
#[derive(Serialize, Debug, Default, Clone, PartialEq)]
pub struct Wan {
    pub connected: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub uptime_s: Option<u64>,
    /// Only compared between samples, never reported.
    #[serde(skip)]
    pub external_ip: Option<String>,
}

#[derive(Serialize, Debug, Default, Clone, PartialEq)]
pub struct Sample {
    /// Unix seconds.
    pub t: u64,
    /// None: no Wi-Fi (wired) or the OS shares nothing about it.
    pub wifi: Option<Link>,
    /// The router answered (TCP 53/80/443); None: no router known at all (no route, no address).
    pub gateway: Option<bool>,
    /// Public addresses that answered, of 2.
    pub internet: u8,
    pub dns: bool,
    pub wan: Option<Wan>,
}

#[derive(Serialize, Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// This computer's Wi-Fi link dropped (the router stayed up).
    Wifi,
    /// The Wi-Fi was too weak to carry anything.
    WeakWifi,
    /// The router stopped answering while its Wi-Fi stayed on.
    RouterHangs,
    /// The router was off (its Wi-Fi or cable link gone) and came back: it restarted itself.
    RouterRestarted,
    /// The router answered, its internet line didn't (or the router said so, or the line reconnected).
    Line,
    /// It lost its line, then restarted itself.
    LineRestarted,
    /// Only name lookups failed.
    Dns,
}

#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct Outage {
    pub kind: Kind,
    pub from: u64,
    pub to: u64,
    /// Still going when the watch ended.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub ongoing: bool,
    /// The router's own word for it (IGD NewLastConnectionError), when it gave one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum St {
    NoWifi,
    Silent,
    Line,
    Dns,
}

fn state(s: &Sample) -> Option<St> {
    // Everything answers: no drop, whatever the Wi-Fi says (another link may carry it).
    if s.gateway == Some(true) && s.internet > 0 && s.dns && s.wan.as_ref().is_none_or(|w| w.connected) {
        return None;
    }
    if s.wifi.as_ref().is_some_and(|w| !w.associated) {
        return Some(St::NoWifi);
    }
    if s.gateway != Some(true) {
        return Some(St::Silent);
    }
    if s.internet == 0 || s.wan.as_ref().is_some_and(|w| !w.connected) {
        return Some(St::Line);
    }
    (!s.dns).then_some(St::Dns)
}

fn uptime(s: &Sample) -> Option<u64> {
    s.wan.as_ref()?.uptime_s
}

/// The router's line came back fresh after `before`: its uptime is lower than the time between them allows.
fn reset(before: &Sample, after: &Sample) -> bool {
    match (uptime(before), uptime(after)) {
        (Some(a), Some(b)) => b + 30 < a + after.t.saturating_sub(before.t),
        _ => false,
    }
}

fn new_ip(a: &Sample, b: &Sample) -> bool {
    let ip = |s: &Sample| s.wan.as_ref().and_then(|w| w.external_ip.clone());
    matches!((ip(a), ip(b)), (Some(x), Some(y)) if x != y)
}

/// Every drop in `samples` (in time order): runs of at least two bad samples, or one with the router's own sign of a
/// reconnect (its uptime reset, a new public address), and reconnects with no bad sample at all.
pub fn drops(samples: &[Sample]) -> Vec<Outage> {
    let mut out: Vec<Outage> = vec![];
    let mut i = 0;
    while i < samples.len() {
        if state(&samples[i]).is_none() {
            // A reconnect between two good samples (a new address, the router's line uptime reset).
            if let Some(p) = i.checked_sub(1).map(|p| &samples[p]).filter(|p| state(p).is_none() && samples[i].t - p.t <= ASLEEP) {
                if reset(p, &samples[i]) || new_ip(p, &samples[i]) {
                    out.push(Outage { kind: Kind::Line, from: p.t, to: samples[i].t, ongoing: false, error: error_of(&samples[i..=i]) });
                }
            }
            i += 1;
            continue;
        }
        let start = i;
        while i + 1 < samples.len() && state(&samples[i + 1]).is_some() && samples[i + 1].t - samples[i].t <= ASLEEP {
            i += 1;
        }
        let (run, last) = (&samples[start..=i], i);
        let before = start.checked_sub(1).map(|b| &samples[b]).filter(|b| run[0].t - b.t <= ASLEEP);
        let after = samples.get(last + 1).filter(|a| a.t - run[run.len() - 1].t <= ASLEEP && state(a).is_none());
        i += 1;
        let restarted = matches!((before, after), (Some(b), Some(a)) if reset(b, a));
        if run.len() < 2 && !restarted && !matches!((before, after), (Some(b), Some(a)) if new_ip(b, a)) {
            continue;
        }
        let (from, to) = (run[0].t, run[run.len() - 1].t + EVERY.as_secs());
        out.push(Outage { kind: classify(run, before, after, restarted), from, to, ongoing: last + 1 == samples.len(), error: error_of(run) });
    }
    // A restart soon after the line dropped (or with line trouble inside it): it loses its line and restarts.
    let mut merged: Vec<Outage> = vec![];
    for d in out {
        if d.kind == Kind::RouterRestarted && merged.last().is_some_and(|p| p.kind == Kind::Line && d.from.saturating_sub(p.to) <= SAME_TROUBLE) {
            let p = merged.pop().expect("checked");
            merged.push(Outage { kind: Kind::LineRestarted, from: p.from, error: d.error.clone().or(p.error), ..d });
        } else {
            merged.push(d);
        }
    }
    merged
}

fn error_of(run: &[Sample]) -> Option<String> {
    run.iter().rev().find_map(|s| s.wan.as_ref()?.last_error.clone())
}

fn classify(run: &[Sample], before: Option<&Sample>, after: Option<&Sample>, restarted: bool) -> Kind {
    let has = |st: St| run.iter().any(|s| state(s) == Some(st));
    let secs = run[run.len() - 1].t - run[0].t + EVERY.as_secs();
    let link_before = before.and_then(|b| b.wifi.as_ref());
    // Back with a line uptime shorter than the drop (plus the time a router takes to boot): it started afresh.
    let fresh = restarted || after.and_then(uptime).is_some_and(|u| u < secs + 180);
    let line_too = has(St::Line) || before.is_some_and(|b| b.wan.as_ref().is_some_and(|w| !w.connected || w.last_error.is_some()));
    let restart = |line: bool| if line { Kind::LineRestarted } else { Kind::RouterRestarted };
    if has(St::NoWifi) {
        // The network vanished right after a good signal, long enough for a boot: the router's radio went off.
        return if fresh || (link_before.is_some_and(Link::strong) && secs >= GONE) {
            restart(line_too)
        } else if link_before.is_some_and(Link::weak) {
            Kind::WeakWifi
        } else {
            Kind::Wifi
        };
    }
    if has(St::Silent) {
        let associated = run.iter().any(|s| s.wifi.as_ref().is_some_and(|w| w.associated));
        // Wired and the link itself gone (no route), long enough for a boot: the router was off.
        let link_gone = !associated && run.iter().all(|s| s.gateway.is_none()) && secs >= GONE;
        if fresh || link_gone {
            return restart(line_too);
        }
        if run.iter().any(|s| s.wifi.as_ref().is_some_and(Link::weak)) {
            return Kind::WeakWifi;
        }
        return Kind::RouterHangs;
    }
    if has(St::Line) {
        return Kind::Line;
    }
    Kind::Dns
}

/// The answer's root cause: the worst trouble seen (losing the line and restarting wins), else the most frequent.
pub fn root(drops: &[Outage]) -> &'static str {
    const ORDER: [Kind; 7] = [Kind::LineRestarted, Kind::RouterRestarted, Kind::Line, Kind::RouterHangs, Kind::WeakWifi, Kind::Wifi, Kind::Dns];
    if drops.iter().any(|d| d.kind == Kind::LineRestarted) {
        return id(Kind::LineRestarted);
    }
    let count = |k: Kind| drops.iter().filter(|d| d.kind == k).count();
    ORDER.iter().copied().filter(|k| count(*k) > 0).max_by_key(|k| (count(*k), std::cmp::Reverse(ORDER.iter().position(|o| o == k)))).map_or("watch.none", id)
}

fn id(k: Kind) -> &'static str {
    match k {
        Kind::Wifi => "watch.wifi",
        Kind::WeakWifi => "watch.weak_wifi",
        Kind::RouterHangs => "watch.router_hangs",
        Kind::RouterRestarted => "watch.router_restarts",
        Kind::Line => "watch.line",
        Kind::LineRestarted => "watch.line_restarts",
        Kind::Dns => "watch.dns",
    }
}

/// Seconds east of UTC (the local time zone, now).
pub fn utc_offset() -> i64 {
    #[cfg(unix)]
    unsafe {
        let t = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&t, &mut tm);
        tm.tm_gmtoff as i64
    }
    #[cfg(windows)]
    unsafe {
        use windows::Win32::System::Time::{GetTimeZoneInformation, TIME_ZONE_INFORMATION};
        let mut tz = TIME_ZONE_INFORMATION::default();
        // 2: TIME_ZONE_ID_DAYLIGHT.
        let id = GetTimeZoneInformation(&mut tz);
        -i64::from(tz.Bias + if id == 2 { tz.DaylightBias } else { tz.StandardBias }) * 60
    }
    #[cfg(not(any(unix, windows)))]
    0
}

/// `HH:MM` local time.
pub fn clock(t: u64, offset: i64) -> String {
    let s = (t as i64 + offset).rem_euclid(86400);
    format!("{:02}:{:02}", s / 3600, s % 3600 / 60)
}

/// One timeline line: when, and what failed (the user's report, and the provider's).
pub fn line(d: &Outage, offset: i64) -> String {
    let (from, to) = (clock(d.from, offset), clock(d.to, offset));
    // A reconnect seen between two good samples (the router's uptime reset, a new public address).
    if d.kind == Kind::Line && d.to - d.from < 2 * EVERY.as_secs() {
        return format!("{from}: the internet line dropped and reconnected");
    }
    if d.ongoing {
        return match d.kind {
            Kind::Wifi | Kind::WeakWifi => format!("From {from}: the Wi-Fi connection is lost"),
            Kind::RouterHangs => format!("From {from}: the router does not answer"),
            Kind::RouterRestarted | Kind::LineRestarted => format!("From {from}: the router is off or restarting"),
            Kind::Line => format!("From {from}: the router's internet line is down"),
            Kind::Dns => format!("From {from}: website names can't be looked up"),
        };
    }
    match d.kind {
        Kind::Wifi => format!("{from} to {to}: the Wi-Fi connection was lost"),
        Kind::WeakWifi => format!("{from} to {to}: the Wi-Fi signal was too weak"),
        Kind::RouterHangs => format!("{from} to {to}: the router stopped answering"),
        Kind::RouterRestarted => format!("{from} to {to}: the router went off and restarted"),
        Kind::Line => format!("{from} to {to}: the router lost its internet line"),
        Kind::LineRestarted => format!("{from} to {to}: the router lost its internet line and restarted"),
        Kind::Dns => format!("{from} to {to}: website names could not be looked up"),
    }
}

/// The times of the drops, for the provider ("14:02, 14:31").
fn times(drops: &[Outage], offset: i64) -> String {
    drops.iter().map(|d| clock(d.from, offset)).collect::<Vec<_>>().join(", ")
}

fn layer(k: Kind) -> Layer {
    match k {
        Kind::Wifi | Kind::WeakWifi => Layer::Association,
        Kind::RouterHangs => Layer::Ip,
        Kind::Dns => Layer::Dns,
        _ => Layer::Upstream,
    }
}

/// What the watch saw, as the report History keeps (English; the service renders it in the reader's language).
/// `minutes`: how long it watched; `stopped`: the user stopped it.
pub fn report(samples: &[Sample], offset: i64, stopped: bool) -> Report {
    let drops = drops(samples);
    let root = root(&drops);
    let minutes = samples.first().zip(samples.last()).map_or(0, |(a, b)| (b.t - a.t + 30) / 60);
    let at = times(&drops, offset);
    // Restarted by itself twice or more with no line trouble: a reboot loop (issue #34), whose usual causes are the
    // power adapter or the router itself; restarting it again never helps.
    let looping = root == "watch.router_restarts" && drops.iter().filter(|d| d.kind == Kind::RouterRestarted).count() >= 2;
    let summary = match root {
        _ if looping => "Your router keeps restarting by itself, usually because its power adapter or the router itself is failing. Your computer is fine.".to_string(),
        "watch.line_restarts" => "Your router keeps losing its internet line and then restarts itself. Your computer is fine.".to_string(),
        "watch.router_restarts" => "Your router restarted itself while I watched. Your computer is fine.".to_string(),
        "watch.line" => "Your router lost its connection to the internet provider while I watched. Your computer and Wi-Fi are fine.".to_string(),
        "watch.router_hangs" => "Your router stopped answering for a while, though its Wi-Fi stayed on. Your computer is fine.".to_string(),
        "watch.weak_wifi" => "The Wi-Fi signal here is too weak at times: the connection drops while the router and the line are fine.".to_string(),
        "watch.wifi" => "This computer's Wi-Fi connection dropped while the router and the line were fine.".to_string(),
        "watch.dns" => "Only looking up website names failed for a while. The connection itself held.".to_string(),
        _ if stopped => format!("Nothing dropped while I watched ({minutes} min)."),
        _ => format!("The connection held the whole time I watched ({minutes} min)."),
    };
    // Whole sentences, so each has its translation.
    let steps: Vec<String> = match root {
        _ if looping => vec![
            "Check that the router's power adapter is plugged in firmly and that the router has air around it and isn't hot.".into(),
            "If you have another power adapter that fits the router (same plug and voltage), try it.".into(),
            format!("Otherwise tell your provider: my router keeps restarting by itself. It happened at {at}. Please replace it."),
        ],
        "watch.line_restarts" => vec![
            format!("Tell your provider: my router keeps losing its internet line and then restarts itself. It happened at {at}. My computer and Wi-Fi work."),
            "Ask them to measure your line and to send a technician if the values are bad.".into(),
            "Check that the router's cable goes straight into the wall socket, with no splitter or extension in between.".into(),
        ],
        "watch.router_restarts" => vec![
            "Check that the router's power adapter is plugged in firmly and that the router has air around it and isn't hot.".into(),
            format!("Tell your provider: my router restarts itself. It happened at {at}. My computer works."),
            "If it keeps restarting, ask them to replace the router.".into(),
        ],
        "watch.line" => vec![
            format!("Tell your provider: my router loses its internet line. It happened at {at}. My computer and Wi-Fi work."),
            "Ask them to measure your line and to send a technician if the values are bad.".into(),
            "Check that the router's cable goes straight into the wall socket, with no splitter or extension in between.".into(),
        ],
        "watch.router_hangs" => vec![
            "Make sure the router has air around it and isn't hot.".into(),
            format!("Tell your provider: my router stops answering while its Wi-Fi stays on. It happened at {at}. My computer works."),
            "If it keeps happening, ask them for a firmware update or a new router.".into(),
        ],
        "watch.weak_wifi" | "watch.wifi" => vec![
            "Use the computer closer to the router, or put the router higher up and in the open.".into(),
            "If you have a Wi-Fi extender, plug it in halfway between the router and this computer.".into(),
        ],
        "watch.dns" => vec!["If websites still don't open at times, restart the router once.".into()],
        _ => vec!["If it drops again, ask me to watch again while it happens.".into()],
    };
    let mut findings: Vec<Finding> = drops
        .iter()
        .map(|d| Finding::bad("watch.drop", layer(d.kind), &line(d, offset), json!({"kind": d.kind, "from": d.from, "to": d.to, "ongoing": d.ongoing, "router_error": d.error})))
        .collect();
    let wifi = samples.iter().any(|s| s.wifi.as_ref().is_some_and(|w| w.signal.is_some() || w.rssi.is_some()));
    let igd = samples.iter().any(|s| s.wan.is_some());
    let worst = samples.iter().filter_map(|s| s.wifi.as_ref()?.rssi).min();
    findings.push(Finding::ok(
        "watch.checked",
        Layer::Upstream,
        &format!("Checked every 5 seconds for {minutes} min: the Wi-Fi, the router, the internet and name lookups."),
        json!({"samples": samples.len(), "minutes": minutes, "wifi_facts": wifi, "router_status": igd, "weakest_rssi": worst, "stopped": stopped}),
    ));
    let mut details = drops.iter().map(|d| line(d, offset)).collect::<Vec<_>>();
    if let Some(e) = drops.iter().find_map(|d| d.error.as_deref()) {
        details.push(format!("The router reported: {e}."));
    }
    if !igd {
        details.push("The router shares no status of its own (UPnP), so a restart is told by its Wi-Fi or cable going away.".into());
    }
    let status = match root {
        "watch.none" | "watch.dns" => Status::Healthy,
        "watch.weak_wifi" | "watch.wifi" => Status::NeedsUser,
        _ => Status::NotYourFault,
    };
    Report {
        root_cause: Some(root.into()),
        status,
        summary,
        findings,
        steps_for_user: steps,
        steps_reason: Some("physical".into()),
        details: details.join(" "),
        ..crate::failed_report("internet", "")
    }
}

/// What a sample needs from the OS: the router, the DNS servers, the Wi-Fi link.
#[derive(Debug, Default, Clone)]
pub struct Local {
    pub gateway: Option<Ipv4Addr>,
    pub dns: Vec<Ipv4Addr>,
    pub wifi: Option<Link>,
}

#[cfg(target_os = "macos")]
fn local() -> Local {
    use crate::macos::sc;
    let ip = |v: &Value| v.as_str().and_then(|s| s.parse::<Ipv4Addr>().ok());
    let g = sc::get("State:/Network/Global/IPv4");
    let dns = sc::get("State:/Network/Global/DNS")["ServerAddresses"].as_array().map(|a| a.iter().filter_map(ip).collect()).unwrap_or_default();
    let wifi = crate::macos::wifi::link();
    // Wired (the primary interface isn't the Wi-Fi): the Wi-Fi says nothing about this connection.
    let wired = g["PrimaryInterface"].as_str().is_some_and(|p| wifi.as_ref().is_none_or(|(name, _)| name != p));
    Local { gateway: ip(&g["Router"]), dns, wifi: wifi.filter(|_| !wired).map(|(_, l)| l) }
}

#[cfg(target_os = "linux")]
fn local() -> Local {
    use crate::linux::probes;
    let mut c = crate::linux::Ctx::new(None, Default::default());
    let routes = c.json(&["ip", "-j", "route", "show", "default"]);
    let gateway = probes::default_gateway(&routes);
    let dev = routes.as_array().and_then(|r| r.first()).and_then(|r| r["dev"].as_str()).map(String::from);
    let mut dns = probes::resolv_conf_servers(&c.read("/run/systemd/resolve/resolv.conf"));
    if dns.is_empty() {
        dns = probes::resolv_conf_servers(&c.read("/etc/resolv.conf"));
    }
    // NetworkManager's Wi-Fi device: connected or not, then the link it last saw (no new scan).
    let devs = c.run(&["nmcli", "-t", "-f", "DEVICE,TYPE,STATE", "device"]).unwrap_or_default();
    let wl = devs.lines().map(|l| l.split(':').collect::<Vec<_>>()).find(|f| f.len() >= 3 && f[1] == "wifi").map(|f| (f[0].to_string(), f[2].starts_with("connected")));
    let wired = dev.as_deref().is_some_and(|d| wl.as_ref().is_none_or(|(n, _)| n != d));
    let wifi = wl.filter(|_| !wired).map(|(name, up)| {
        let w = up.then(|| probes::wifi_of(&c.run(&["nmcli", "-t", "-f", probes::WIFI_FIELDS, "device", "wifi", "list", "ifname", &name, "--rescan", "no"]).unwrap_or_default())).flatten();
        Link { associated: up, signal: w.as_ref().map(|w| w.signal), channel: w.as_ref().and_then(|w| w.channel), bssid: w.as_ref().and_then(|w| w.bssid), ..Link::default() }
    });
    Local { gateway, dns, wifi }
}

#[cfg(windows)]
fn local() -> Local {
    // shortcut: the route and DNS servers through PowerShell, read once a minute (the run loop's `REREAD`); the
    // Wi-Fi link in-process every sample. Upgrade to GetAdaptersAddresses if a minute's lag ever matters.
    let v = crate::win::ps_json("Get-NetRoute -DestinationPrefix 0.0.0.0/0 -EA SilentlyContinue | sort RouteMetric | select -First 1 | % { @{gw=$_.NextHop; dns=@((Get-DnsClientServerAddress -InterfaceIndex $_.ifIndex -AddressFamily IPv4 -EA SilentlyContinue).ServerAddresses); wifi=((Get-NetAdapter -InterfaceIndex $_.ifIndex -EA SilentlyContinue).NdisPhysicalMedium -eq 9)} }").unwrap_or_default();
    let ip = |v: &Value| v.as_str().and_then(|s| s.parse::<Ipv4Addr>().ok());
    let dns = match &v["dns"] {
        Value::Array(a) => a.iter().filter_map(ip).collect(),
        d => ip(d).into_iter().collect(),
    };
    let wired = v["wifi"] == false;
    Local { gateway: ip(&v["gw"]), dns, wifi: if wired { None } else { crate::win::wlan::link() } }
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
fn local() -> Local {
    Local::default()
}

#[cfg(windows)]
fn wifi_now() -> Option<Link> {
    crate::win::wlan::link()
}
#[cfg(target_os = "macos")]
fn wifi_now() -> Option<Link> {
    crate::macos::wifi::link().map(|(_, l)| l)
}
#[cfg(not(any(target_os = "macos", windows)))]
fn wifi_now() -> Option<Link> {
    local().wifi
}

fn any_socket(t: socket2::Type, p: socket2::Protocol) -> std::io::Result<socket2::Socket> {
    socket2::Socket::new(socket2::Domain::IPV4, t, Some(p))
}

fn tcp(to: SocketAddrV4) -> bool {
    router::tcp_answers(&any_socket, *to.ip(), to.port(), Duration::from_millis(1500))
}

/// One sample: the checks run side by side, so a dead path costs about 3 s, not their sum.
pub fn sample(l: &Local, wifi: Option<Link>, igd: &[Device]) -> Sample {
    let gw = l.gateway;
    let server = l.dns.first().copied().or(gw);
    std::thread::scope(|s| {
        let g = s.spawn(move || gw.map(|g| router::answers(&any_socket, g)));
        let p: Vec<_> = PUBLIC.iter().map(|a| s.spawn(move || tcp(*a))).collect();
        let d = s.spawn(move || server.is_some_and(|sv| crate::net::dns_a(sv, Ipv4Addr::UNSPECIFIED, None, crate::net::PROBE_HOST).is_ok_and(|r| !r.is_empty())));
        let w = s.spawn(move || gw.and_then(|g| wan(g, igd)));
        Sample {
            t: now(),
            wifi,
            gateway: g.join().unwrap_or(None),
            internet: p.into_iter().map(|h| h.join().unwrap_or(false)).filter(|ok| *ok).count() as u8,
            dns: d.join().unwrap_or(false),
            wan: w.join().unwrap_or(None),
        }
    })
}

/// The router's IGD status and external address (Get actions only), from the devices found at the start.
fn wan(gw: Ipv4Addr, igd: &[Device]) -> Option<Wan> {
    if igd.is_empty() {
        return None;
    }
    let (mut st, mut ext) = (vec![], vec![]);
    for d in igd {
        st.extend(router::query(&any_socket, gw, d, Query::StatusInfo));
        ext.extend(router::query(&any_socket, gw, d, Query::ExternalIp));
    }
    let w = router::wan_of(&st, &ext, &[])?;
    w.connection.as_ref()?;
    Some(Wan { connected: w.connected(), last_error: w.last_error, uptime_s: w.uptime_s, external_ip: w.external_ip })
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Scripted timelines, one per class (the simulator's `watch` and the tests): tokens `<state><seconds>`, sampled every
/// 5 s from a fixed start. `o` fine; `w` this computer's Wi-Fi lost (the router stays up); `k` a weak Wi-Fi that
/// carries nothing; `s` the router silent while its Wi-Fi stays on; `r` the router off (its Wi-Fi gone) and back
/// restarted; `R` the same on a cable (no route at all); `l` the router's line down; `d` only name lookups fail;
/// `p` one fine sample after a reconnect (new public address). `igd`: the router shares its status over UPnP.
pub fn scripted(name: &str) -> Option<Vec<Sample>> {
    let (script, igd) = match name {
        "none" => ("o600", true),
        "wifi" => ("o300 w20 o400 w15 o300", false),
        "weak_wifi" => ("o200 k30 o300 k25 o200", false),
        "router_hangs" => ("o300 s90 o400 s60 o200", false),
        "router_restarts" => ("o300 r120 o600 r150 o200", true),
        "router_restarts_wired" => ("o300 R120 o600 R150 o200", false),
        "router_restarts_once" => ("o300 r120 o900", true),
        "line" => ("o300 l60 o500 l90 o200", true),
        "line_reconnect" => ("o300 p5 o500 p5 o200", true),
        // The Vodafone Station of issue #45: the cable line drops, then the router restarts itself; no UPnP status.
        "line_restarts" => ("o240 l60 r150 o900 l45 r140 o300", false),
        "dns" => ("o300 d30 o300 d40 o200", false),
        _ => return None,
    };
    let t0 = 1_797_000_000u64;
    let (mut t, mut up_from, mut ip) = (t0, t0 - 86_400, 1u8);
    let mut out = vec![];
    for tok in script.split_whitespace() {
        let (st, secs) = tok.split_at(1);
        let end = t + secs.parse::<u64>().ok()?;
        let st = st.chars().next()?;
        if st == 'p' {
            (up_from, ip) = (t, ip + 1);
        }
        while t < end {
            let good = Link { associated: true, signal: Some(80), rssi: Some(-58), noise: Some(-92), tx_mbps: Some(300.0), channel: Some(36), bssid: Some([2, 0, 0, 0, 0, 1]) };
            let mut s = Sample { t, wifi: Some(good.clone()), gateway: Some(true), internet: 2, dns: true, wan: None };
            match st {
                'w' => (s.wifi, s.gateway, s.internet, s.dns) = (Some(Link::default()), Some(false), 0, false),
                'k' => (s.wifi, s.gateway, s.internet) = (Some(Link { signal: Some(18), rssi: Some(-86), ..good }), Some(false), 0),
                's' => (s.gateway, s.internet) = (Some(false), 0),
                'r' => (s.wifi, s.gateway, s.internet) = (Some(Link::default()), None, 0),
                'R' => (s.wifi, s.gateway, s.internet) = (None, None, 0),
                'l' => s.internet = 0,
                'd' => s.dns = false,
                _ => {}
            }
            if st == 'R' || out.last().is_some_and(|p: &Sample| p.wifi.is_none()) {
                s.wifi = None;
            }
            if igd && s.gateway == Some(true) {
                s.wan = Some(Wan {
                    connected: st != 'l',
                    last_error: (st == 'l').then(|| "ERROR_NO_CARRIER".to_string()),
                    uptime_s: Some(t - up_from),
                    external_ip: Some(format!("203.0.113.{ip}")),
                });
            }
            out.push(s);
            t += EVERY.as_secs();
        }
        // The router booted while it was off: its line uptime starts when it is back.
        if matches!(st, 'r' | 'R') {
            up_from = t;
        }
    }
    Some(out)
}

/// Repairs hold this up while they run: what they do to the Wi-Fi is no drop of the user's.
static PAUSED: AtomicUsize = AtomicUsize::new(0);

pub struct Pause;
impl std::ops::Drop for Pause {
    fn drop(&mut self) {
        PAUSED.fetch_sub(1, Ordering::SeqCst);
    }
}
/// Samples are skipped while the returned guard lives (a repair is running).
pub fn pause() -> Pause {
    PAUSED.fetch_add(1, Ordering::SeqCst);
    Pause
}

/// Samples until `stop`, `longest` or `ENOUGH` drops that ended; `each` sees every sample and the drops so far.
pub fn run(stop: &AtomicBool, longest: Duration, mut each: impl FnMut(&Sample, &[Outage])) -> Vec<Sample> {
    const REREAD: usize = 12;
    let start = Instant::now();
    let mut samples: Vec<Sample> = vec![];
    let mut l = local();
    let look = |g: Option<Ipv4Addr>| g.map(|g| router::look(&any_socket, g, None).upnp).unwrap_or_default();
    let mut igd = look(l.gateway);
    let mut n = 0usize;
    while !stop.load(Ordering::SeqCst) && start.elapsed() < longest {
        let t0 = Instant::now();
        if PAUSED.load(Ordering::SeqCst) == 0 {
            n += 1;
            if n % REREAD == 0 {
                // The route and DNS servers again (a router back from a restart may hand out new ones); a router that
                // shares its status again after a restart is looked up again.
                let fresh = local();
                if fresh.gateway.is_some() {
                    if fresh.gateway != l.gateway || igd.is_empty() && n % (REREAD * 5) == 0 {
                        igd = look(fresh.gateway);
                    }
                    l = fresh;
                }
            }
            // Wired (no Wi-Fi in `local`): the Wi-Fi's state says nothing about this connection.
            let s = sample(&l, if l.wifi.is_some() { wifi_now() } else { None }, &igd);
            // Back after a drop with no IGD answer although it had one: its control address may have moved.
            if s.gateway == Some(true) && s.wan.is_none() && !igd.is_empty() {
                igd = look(l.gateway);
            }
            samples.push(s);
            let d = drops(&samples);
            each(samples.last().expect("pushed"), &d);
            if d.iter().filter(|d| !d.ongoing).count() >= ENOUGH {
                break;
            }
        }
        let left = EVERY.saturating_sub(t0.elapsed());
        // Short naps, so a stop is seen within a second.
        let until = Instant::now() + left;
        while Instant::now() < until && !stop.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(250).min(until - Instant::now()));
        }
    }
    samples
}

/// The service's one watch: started by the user's yes, it outlives the window and ends in a History report.
struct Job {
    started: u64,
    stop: Arc<AtomicBool>,
    samples: usize,
    drops: usize,
    /// The finished report, until the service has told the GUIs (`take_done`).
    done: Option<Report>,
    running: bool,
}

static JOB: Mutex<Option<Job>> = Mutex::new(None);

fn job() -> std::sync::MutexGuard<'static, Option<Job>> {
    JOB.lock().unwrap_or_else(|e| e.into_inner())
}

/// Starts the watch for `user` (their SID / uid: the report is theirs). False: one is already running.
pub fn start(user: Option<String>) -> bool {
    let mut j = job();
    if j.as_ref().is_some_and(|j| j.running) {
        return false;
    }
    let stop = Arc::new(AtomicBool::new(false));
    *j = Some(Job { started: now(), stop: stop.clone(), samples: 0, drops: 0, done: None, running: true });
    drop(j);
    std::thread::spawn(move || {
        let samples = run(&stop, LONGEST, |_, d| {
            if let Some(j) = job().as_mut() {
                j.samples += 1;
                j.drops = d.len();
            }
        });
        let mut r = report(&samples, utc_offset(), stop.load(Ordering::SeqCst));
        r.user = user;
        let _ = crate::save_report(&crate::reports_dir(), &r);
        if let Some(j) = job().as_mut() {
            j.running = false;
            j.done = Some(r);
        }
    });
    true
}

/// Ends the running watch early; its report says what it saw so far. False: none was running.
pub fn stop() -> bool {
    job().as_ref().filter(|j| j.running).is_some_and(|j| {
        j.stop.store(true, Ordering::SeqCst);
        true
    })
}

pub fn running() -> bool {
    job().as_ref().is_some_and(|j| j.running)
}

/// For the GUI: `{"running", "minutes", "drops", "summary"}` (the line it shows); Null when no watch is running.
pub fn status() -> Value {
    let j = job();
    let Some(j) = j.as_ref().filter(|j| j.running) else { return Value::Null };
    let minutes = now().saturating_sub(j.started) / 60;
    let summary = match j.drops {
        0 => format!("Watching the connection: {minutes} of 60 min, no drops so far."),
        n => format!("Watching the connection: {minutes} of 60 min, drops so far: {n}."),
    };
    json!({"running": true, "minutes": minutes, "drops": j.drops, "summary": summary})
}

/// The newest watch report `user` may see from the last 3 hours (History), for the assistant's `watch_result`.
pub fn latest(user: Option<&str>) -> Option<Report> {
    // Run ids start with the UTC time (`2026-11-27T15:04:05Z`), so they compare as text.
    let since = crate::utc(now().saturating_sub(3 * 3600));
    let fresh = |r: &Report| r.root_cause.as_deref().is_some_and(|c| c.starts_with("watch.")) && r.visible_to(user) && r.run_id.get(..20).is_some_and(|t| t >= since.as_str());
    crate::history(&crate::reports_dir(), 50, fresh).into_iter().next()
}

/// The finished watch's report, once.
pub fn take_done() -> Option<Report> {
    job().as_mut()?.done.take()
}

#[cfg(test)]
mod tests;
