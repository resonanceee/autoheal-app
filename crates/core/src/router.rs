//! The home router, without its password: who it is (SSDP and the UPnP device description, the admin page's title,
//! the maker of its MAC), what it says about its own internet line (UPnP IGD), and the checks that tell a dead
//! provider line from a router that hangs. Plain sockets, so every OS shares it; each OS passes a `Bind` that pins
//! the sockets to the interface it probes. Read-only by construction: the only SOAP requests it can build are the
//! `Query` Get actions, and it only talks to the gateway's own address. Research and specs: docs/DESIGN.md.

use crate::{Finding, Layer};
use serde::{Deserialize, Serialize};
use serde_json::json;
use socket2::{Protocol, Socket, Type};
use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket};
use std::time::{Duration, Instant};

/// A new socket pinned to the probed interface and its source address.
pub type Bind<'a> = &'a dyn Fn(Type, Protocol) -> std::io::Result<Socket>;

const SSDP: SocketAddrV4 = SocketAddrV4::new(Ipv4Addr::new(239, 255, 255, 250), 1900);
/// MX 1 (UDA 1.1: devices answer within MX seconds, MX at least 1), plus a small margin: users wait on this.
const SSDP_WAIT: Duration = Duration::from_millis(1100);
const IO: Duration = Duration::from_secs(3);
/// Router descriptions and admin pages are small; a bigger answer is cut here.
const MAX_BODY: usize = 256 * 1024;

/// One SSDP answer: where the device description is and the SERVER header.
#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct Reply {
    pub location: String,
    pub server: String,
}

/// An M-SEARCH response (`HTTP/1.1 200 OK`, headers case-insensitive).
pub fn ssdp_reply(text: &str) -> Option<Reply> {
    if !text.starts_with("HTTP/1.1 200") {
        return None;
    }
    Some(Reply { location: header(text, "LOCATION")?, server: header(text, "SERVER").unwrap_or_default() })
}

/// Header `name` of an HTTP head.
pub fn header(head: &str, name: &str) -> Option<String> {
    head.lines().skip(1).find_map(|l| {
        let (k, v) = l.split_once(':')?;
        k.trim().eq_ignore_ascii_case(name).then(|| v.trim().to_string())
    })
}

/// The UPnP root devices of `gw`: one M-SEARCH for `upnp:rootdevice` (TTL 2, as UDA 1.1 says); other hosts' answers
/// are ignored. A router may run several (a FRITZ!Box: IGD and TR-064).
pub fn search(bind: Bind, gw: Ipv4Addr) -> Vec<Reply> {
    let Ok(s) = bind(Type::DGRAM, Protocol::UDP) else { return vec![] };
    if let Some(a) = s.local_addr().ok().and_then(|a| a.as_socket_ipv4()).filter(|a| !a.ip().is_unspecified()) {
        let _ = s.set_multicast_if_v4(a.ip());
    }
    let _ = s.set_multicast_ttl_v4(2);
    let s: UdpSocket = s.into();
    let msg = "M-SEARCH * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\nMAN: \"ssdp:discover\"\r\nMX: 1\r\nST: upnp:rootdevice\r\nUSER-AGENT: Autoheal/1 UPnP/1.1 Autoheal/1\r\n\r\n";
    // Twice: UDP may lose one (UDA 1.1 asks control points to repeat it).
    if s.send_to(msg.as_bytes(), SSDP).is_err() || s.send_to(msg.as_bytes(), SSDP).is_err() {
        return vec![];
    }
    let end = Instant::now() + SSDP_WAIT;
    let mut out: Vec<Reply> = vec![];
    let mut buf = [0u8; 2048];
    while let Some(left) = end.checked_duration_since(Instant::now()).filter(|d| !d.is_zero()) {
        let _ = s.set_read_timeout(Some(left));
        let Ok((n, from)) = s.recv_from(&mut buf) else { break };
        if from.ip() == gw {
            if let Some(r) = ssdp_reply(&String::from_utf8_lossy(&buf[..n])).filter(|r| !out.contains(r)) {
                out.push(r);
            }
        }
    }
    out
}

/// Port and path of `http://<gw>[:port]/path`; None for any other host or scheme, so an answer can't send us elsewhere.
pub fn split_url(url: &str, gw: Ipv4Addr) -> Option<(u16, String)> {
    let rest = url.strip_prefix("http://")?;
    let (hostport, path) = rest.find('/').map_or((rest, "/"), |i| (&rest[..i], &rest[i..]));
    let (host, port) = hostport.split_once(':').map_or(Some((hostport, 80)), |(h, p)| Some((h, p.parse().ok()?)))?;
    (host.parse::<Ipv4Addr>().ok()? == gw).then(|| (port, path.to_string()))
}

/// One HTTP/1.1 exchange with `gw:port` (Connection: close). Returns (head, body), chunked bodies decoded.
fn exchange(bind: Bind, gw: Ipv4Addr, port: u16, req: &str) -> Result<(String, String), String> {
    let s = bind(Type::STREAM, Protocol::TCP).map_err(|e| e.to_string())?;
    s.connect_timeout(&SocketAddr::from((gw, port)).into(), IO).map_err(|e| e.to_string())?;
    let _ = s.set_read_timeout(Some(IO));
    let _ = s.set_write_timeout(Some(IO));
    let mut s: std::net::TcpStream = s.into();
    s.write_all(req.as_bytes()).map_err(|e| e.to_string())?;
    let mut resp = vec![];
    let _ = s.take(MAX_BODY as u64).read_to_end(&mut resp);
    if resp.is_empty() {
        return Err("no answer".into());
    }
    let text = String::from_utf8_lossy(&resp);
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
    let chunked = header(head, "Transfer-Encoding").is_some_and(|v| v.eq_ignore_ascii_case("chunked"));
    Ok((head.to_string(), if chunked { dechunk(body) } else { body.to_string() }))
}

/// A chunked HTTP body joined (stops at the last chunk or at anything malformed).
pub fn dechunk(body: &str) -> String {
    let (mut out, mut rest) = (String::new(), body);
    while let Some((size, after)) = rest.split_once("\r\n") {
        let Ok(n) = usize::from_str_radix(size.split(';').next().unwrap_or("").trim(), 16) else { break };
        if n == 0 || after.len() < n || !after.is_char_boundary(n) {
            out.push_str(&after[..after.len().min(n)].chars().collect::<String>());
            break;
        }
        out.push_str(&after[..n]);
        rest = after[n..].trim_start_matches("\r\n");
    }
    out
}

pub fn get(bind: Bind, gw: Ipv4Addr, port: u16, path: &str) -> Result<(String, String), String> {
    exchange(bind, gw, port, &format!("GET {path} HTTP/1.1\r\nHost: {gw}:{port}\r\nUser-Agent: Autoheal\r\nConnection: close\r\n\r\n"))
}

/// The text of the first `<name>` element (XML entities decoded).
pub fn tag(xml: &str, name: &str) -> Option<String> {
    let open = format!("<{name}>");
    let start = xml.find(&open)? + open.len();
    let end = xml[start..].find(&format!("</{name}>"))? + start;
    Some(unescape(xml[start..end].trim()))
}

/// XML/HTML entities: the five named ones and numeric ones (`&#65;`, `&#x41;`). Others stay as they are.
pub fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        let r = &rest[i..];
        let Some(j) = r[..r.len().min(10)].find(';') else {
            out.push('&');
            rest = &r[1..];
            continue;
        };
        let ent = &r[1..j];
        let c = match ent {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ => ent.strip_prefix("#x").or_else(|| ent.strip_prefix("#X")).map_or_else(|| ent.strip_prefix('#').and_then(|d| d.parse().ok()), |h| u32::from_str_radix(h, 16).ok()).and_then(char::from_u32),
        };
        match c {
            Some(c) => {
                out.push(c);
                rest = &r[j + 1..];
            }
            None => {
                out.push('&');
                rest = &r[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// What a UPnP device description says (the root device's fields; services of every embedded device).
#[derive(Serialize, Deserialize, Debug, Default, Clone, PartialEq)]
pub struct Device {
    pub device_type: Option<String>,
    pub friendly_name: Option<String>,
    pub manufacturer: Option<String>,
    pub model_name: Option<String>,
    pub model_number: Option<String>,
    /// (serviceType, controlURL)
    pub services: Vec<(String, String)>,
    /// Port the description came from: relative control URLs are on it (or on URLBase's, UPnP 1.0).
    #[serde(skip)]
    pub port: u16,
    #[serde(skip)]
    pub url_base: Option<String>,
}

pub fn parse_description(xml: &str) -> Device {
    let services = xml
        .split("<service>")
        .skip(1)
        .filter_map(|s| Some((tag(s, "serviceType")?, tag(s, "controlURL")?)))
        .collect();
    let short = |s: Option<String>| s.map(|v| v.chars().take(80).collect::<String>());
    Device {
        device_type: tag(xml, "deviceType"),
        friendly_name: short(tag(xml, "friendlyName")),
        manufacturer: short(tag(xml, "manufacturer")),
        model_name: short(tag(xml, "modelName")),
        model_number: short(tag(xml, "modelNumber")),
        services,
        port: 0,
        url_base: tag(xml, "URLBase"),
    }
}

/// The SOAP queries Autoheal may send to a router: Get actions only (IGD v1/v2), never one that changes anything.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Query {
    /// WAN*Connection: NewConnectionStatus, NewLastConnectionError, NewUptime.
    StatusInfo,
    /// WAN*Connection: NewExternalIPAddress.
    ExternalIp,
    /// WANCommonInterfaceConfig: NewWANAccessType, NewLayer1Up/DownstreamMaxBitRate, NewPhysicalLinkStatus.
    LinkProperties,
}

impl Query {
    pub fn action(self) -> &'static str {
        match self {
            Query::StatusInfo => "GetStatusInfo",
            Query::ExternalIp => "GetExternalIPAddress",
            Query::LinkProperties => "GetCommonLinkProperties",
        }
    }
    fn serves(self, service_type: &str) -> bool {
        let base = service_type.rsplitn(2, ':').nth(1).unwrap_or("");
        match self {
            Query::StatusInfo | Query::ExternalIp => {
                matches!(base, "urn:schemas-upnp-org:service:WANIPConnection" | "urn:schemas-upnp-org:service:WANPPPConnection")
            }
            Query::LinkProperties => base == "urn:schemas-upnp-org:service:WANCommonInterfaceConfig",
        }
    }
}

/// The SOAP request for `q` on a service (UDA 1.1 control: POST, SOAPAction header, empty in-args).
pub fn soap_request(gw: Ipv4Addr, port: u16, path: &str, service_type: &str, q: Query) -> String {
    let a = q.action();
    let body = format!(
        "<?xml version=\"1.0\"?>\r\n<s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" s:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\"><s:Body><u:{a} xmlns:u=\"{service_type}\"></u:{a}></s:Body></s:Envelope>\r\n"
    );
    format!(
        "POST {path} HTTP/1.1\r\nHost: {gw}:{port}\r\nUser-Agent: Autoheal\r\nContent-Type: text/xml; charset=\"utf-8\"\r\nSOAPAction: \"{service_type}#{a}\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

/// `<NewName>value</NewName>` out-arguments of a SOAP response.
pub fn out_args(xml: &str) -> Vec<(String, String)> {
    let mut out = vec![];
    let mut rest = xml;
    while let Some(i) = rest.find("<New") {
        let r = &rest[i + 1..];
        let Some(j) = r.find('>') else { break };
        let name = &r[..j];
        if name.contains(' ') || name.ends_with('/') {
            rest = &r[j..];
            continue;
        }
        let close = format!("</{name}>");
        let Some(k) = r[j + 1..].find(&close) else { break };
        out.push((name.to_string(), unescape(r[j + 1..j + 1 + k].trim())));
        rest = &r[j + 1 + k..];
    }
    out
}

/// Port and path of a control URL: absolute, or relative to URLBase when there is one, else to the description's URL.
pub fn control_url(d: &Device, ctl: &str, gw: Ipv4Addr) -> Option<(u16, String)> {
    if ctl.starts_with("http://") {
        return split_url(ctl, gw);
    }
    let (port, base) = match &d.url_base {
        Some(b) => split_url(b, gw)?,
        None => (d.port, "/".into()),
    };
    let path = if ctl.starts_with('/') { ctl.to_string() } else { format!("{}/{ctl}", base.trim_end_matches('/')) };
    Some((port, path))
}

/// `q` on every service of `d` that has it: one answer per service, in description order.
fn query(bind: Bind, gw: Ipv4Addr, d: &Device, q: Query) -> Vec<Vec<(String, String)>> {
    let mut out = vec![];
    for (st, ctl) in d.services.iter().filter(|(st, _)| q.serves(st)) {
        let Some((port, path)) = control_url(d, ctl, gw) else { continue };
        if let Ok((head, body)) = exchange(bind, gw, port, &soap_request(gw, port, &path, st, q)) {
            if head.split_whitespace().nth(1) == Some("200") {
                out.push(out_args(&body));
            }
        }
    }
    out
}

/// What the router's UPnP IGD says about its internet line. Values are the IGD's own words (Connected, Up...).
#[derive(Serialize, Deserialize, Debug, Default, Clone, PartialEq)]
pub struct Wan {
    /// WANCommonInterfaceConfig NewPhysicalLinkStatus: Up, Down, Initializing, Unavailable.
    pub link: Option<String>,
    /// WAN*Connection NewConnectionStatus: Connected, Disconnected, Connecting, Unconfigured...
    pub connection: Option<String>,
    pub last_error: Option<String>,
    pub uptime_s: Option<u64>,
    pub external_ip: Option<String>,
    pub access_type: Option<String>,
    pub down_bps: Option<u64>,
    pub up_bps: Option<u64>,
}

fn arg<'a>(a: &'a [(String, String)], name: &str) -> Option<&'a str> {
    a.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str()).filter(|v| !v.is_empty())
}

/// Builds `Wan` from the answers: of several connection services (a FRITZ!Box has IP and PPP), the connected one.
pub fn wan_of(status: &[Vec<(String, String)>], ext: &[Vec<(String, String)>], link: &[Vec<(String, String)>]) -> Option<Wan> {
    if status.is_empty() && link.is_empty() {
        return None;
    }
    let best = status.iter().position(|a| arg(a, "NewConnectionStatus") == Some("Connected")).unwrap_or(0);
    let s = status.get(best).map(Vec::as_slice).unwrap_or(&[]);
    let l = link.first().map(Vec::as_slice).unwrap_or(&[]);
    let own = |v: Option<&str>| v.map(String::from);
    let num = |v: Option<&str>| v.and_then(|x| x.parse().ok());
    Some(Wan {
        link: own(arg(l, "NewPhysicalLinkStatus")),
        connection: own(arg(s, "NewConnectionStatus")),
        last_error: own(arg(s, "NewLastConnectionError")).filter(|e| e != "ERROR_NONE"),
        uptime_s: num(arg(s, "NewUptime")),
        external_ip: ext.get(best).or(ext.first()).and_then(|a| own(arg(a, "NewExternalIPAddress"))),
        access_type: own(arg(l, "NewWANAccessType")),
        down_bps: num(arg(l, "NewLayer1DownstreamMaxBitRate")),
        up_bps: num(arg(l, "NewLayer1UpstreamMaxBitRate")),
    })
}

impl Wan {
    /// The router itself says its line to the provider is down.
    pub fn down(&self) -> bool {
        self.link.as_deref() == Some("Down") || self.connection.as_deref().is_some_and(|c| c != "Connected")
    }
    pub fn connected(&self) -> bool {
        self.connection.as_deref() == Some("Connected") && self.link.as_deref() != Some("Down")
    }
}

/// Who the router is and what it says, all optional: many routers share nothing without a password.
#[derive(Serialize, Deserialize, Debug, Default, Clone, PartialEq)]
pub struct Router {
    pub gateway: Option<Ipv4Addr>,
    pub mac: Option<String>,
    /// Maker by the MAC's first half (IEEE OUI); None for an unknown or randomized MAC.
    pub maker: Option<String>,
    pub upnp: Vec<Device>,
    pub ssdp_server: Option<String>,
    /// The admin page (http://<gateway>/): its HTTP status line, Server header and <title>.
    pub admin_status: Option<String>,
    pub admin_server: Option<String>,
    pub admin_title: Option<String>,
    pub wan: Option<Wan>,
}

impl Router {
    /// The router said anything at all on IP (UPnP, its web page).
    pub fn spoke(&self) -> bool {
        !self.upnp.is_empty() || self.admin_status.is_some()
    }
}

const OUI: &str = include_str!("router_oui.txt");

/// Router maker by MAC (`aa:bb:cc:..`, `AA-BB-CC-..`, macOS arp's `0:4:e:..`): from tools/oui-routers.sh's list
/// of router makers' OUIs.
pub fn maker(mac: &str) -> Option<&'static str> {
    let padded: String = mac.split([':', '-']).map(|p| format!("{p:0>2}")).collect();
    let hex: String = padded.chars().filter(char::is_ascii_hexdigit).take(6).collect::<String>().to_ascii_uppercase();
    // Bit 1 of the first octet: a locally administered (randomized) address has no maker.
    if hex.len() < 6 || u8::from_str_radix(&hex[..2], 16).ok()? & 2 != 0 {
        return None;
    }
    OUI.lines().find_map(|l| {
        let mut w = l.split(' ');
        let name = w.next()?;
        w.any(|p| p == hex).then_some(name)
    })
}

/// The `<title>` of an HTML page, entities decoded, whitespace collapsed; None when empty or not text.
pub fn title(html: &str) -> Option<String> {
    let lower = html.to_ascii_lowercase();
    let start = lower.find("<title")?;
    let start = start + lower[start..].find('>')? + 1;
    let end = start + lower[start..].find("</title>")?;
    let t: String = unescape(&html[start..end]).split_whitespace().collect::<Vec<_>>().join(" ");
    let t: String = t.chars().filter(|c| !c.is_control()).take(80).collect();
    (!t.is_empty()).then_some(t)
}

/// Everything the router shares without a password. Takes about 1 s (the SSDP wait), more when it is slow.
pub fn look(bind: Bind, gw: Ipv4Addr, mac: Option<String>) -> Router {
    let mut r = Router { gateway: Some(gw), maker: mac.as_deref().and_then(maker).map(String::from), mac, ..Router::default() };
    for reply in search(bind, gw) {
        r.ssdp_server.get_or_insert(reply.server.clone());
        let Some((port, path)) = split_url(&reply.location, gw) else { continue };
        if let Ok((head, body)) = get(bind, gw, port, &path) {
            if head.split_whitespace().nth(1) == Some("200") {
                r.upnp.push(Device { port, ..parse_description(&body) });
            }
        }
    }
    let (mut status, mut ext, mut link) = (vec![], vec![], vec![]);
    for d in &r.upnp {
        status.extend(query(bind, gw, d, Query::StatusInfo));
        ext.extend(query(bind, gw, d, Query::ExternalIp));
        link.extend(query(bind, gw, d, Query::LinkProperties));
    }
    r.wan = wan_of(&status, &ext, &link);
    if let Ok((head, body)) = get(bind, gw, 80, "/") {
        r.admin_status = head.lines().next().map(String::from);
        r.admin_server = header(&head, "Server").filter(|s| !s.is_empty());
        r.admin_title = title(&body);
    }
    r
}

/// How long a look at the router stands in for a new one on the healthy path (who it is and its WAN address rarely
/// change; users wait on every internet check).
const CACHE_FOR: u64 = 24 * 3600;
/// A look started in the background belongs to the run that started it.
const PREFETCH_FOR: Duration = Duration::from_secs(120);

/// The cache key: the router's MAC (a new router is a new key), else its address.
fn cache_key(gw: Ipv4Addr, mac: Option<&str>) -> String {
    mac.map_or_else(|| gw.to_string(), |m| m.to_ascii_lowercase())
}

#[derive(Serialize, Deserialize)]
struct Cached {
    key: String,
    at: u64,
    router: Router,
}

fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// The look at router `key` saved in `dir` less than a day before `now`.
pub fn cached(dir: &std::path::Path, key: &str, now: u64) -> Option<Router> {
    let c: Cached = serde_json::from_str(&std::fs::read_to_string(dir.join("router.json")).ok()?).ok()?;
    (c.key == key && now.saturating_sub(c.at) < CACHE_FOR).then_some(c.router)
}

/// Best effort: a data dir this process can't write (a user's `--local` run) just means no cache.
pub fn store(dir: &std::path::Path, key: &str, now: u64, r: &Router) {
    let c = Cached { key: key.into(), at: now, router: r.clone() };
    let _ = std::fs::create_dir_all(dir);
    let _ = serde_json::to_string(&c).map(|t| std::fs::write(dir.join("router.json"), t));
}

type Pending = (Ipv4Addr, Instant, std::thread::JoinHandle<Router>);

/// shortcut: one look in flight per process, enough because the engine runs one diagnosis at a time.
static PENDING: std::sync::Mutex<Option<Pending>> = std::sync::Mutex::new(None);

/// Starts the healthy path's look at the router in the background as soon as the gateway answers, so the probes in
/// between hide its wait. Nothing when a look at this router from the last day is cached.
pub fn prefetch<F>(bind: F, gw: Ipv4Addr, mac: Option<String>)
where
    F: Fn(Type, Protocol) -> std::io::Result<Socket> + Send + 'static,
{
    // Unit tests of the OS probes use fake gateways: no real traffic, no data dir.
    if cfg!(test) || cached(&crate::data_dir(), &cache_key(gw, mac.as_deref()), now_secs()).is_some() {
        return;
    }
    let mut p = PENDING.lock().unwrap_or_else(|e| e.into_inner());
    if p.as_ref().is_some_and(|(g, at, _)| *g == gw && at.elapsed() < PREFETCH_FOR) {
        return;
    }
    *p = Some((gw, Instant::now(), std::thread::spawn(move || look(&bind, gw, mac))));
}

/// A look at `gw` from this run: the one `prefetch` started, else a new one now.
fn fresh(bind: Bind, gw: Ipv4Addr, mac: Option<String>) -> Router {
    let p = PENDING.lock().unwrap_or_else(|e| e.into_inner()).take();
    match p {
        Some((g, at, h)) if g == gw && at.elapsed() < PREFETCH_FOR => h.join().unwrap_or_else(|_| look(bind, gw, mac)),
        _ => look(bind, gw, mac),
    }
}

/// Something answers at `ip:port` over this path: an accept or a refusal (RST) both prove the host is up.
pub fn tcp_answers(bind: Bind, ip: Ipv4Addr, port: u16, timeout: Duration) -> bool {
    bind(Type::STREAM, Protocol::TCP).is_ok_and(|s| match s.connect_timeout(&SocketAddr::from((ip, port)).into(), timeout) {
        Ok(()) => true,
        Err(e) => e.kind() == std::io::ErrorKind::ConnectionRefused,
    })
}

/// The router answers on IP: its DNS, web page or any TCP answer on 53/80/443.
pub fn answers(bind: Bind, gw: Ipv4Addr) -> bool {
    [53u16, 80, 443].iter().any(|p| tcp_answers(bind, gw, *p, Duration::from_secs(1)))
}

/// Whether the failing internet has a more exact cause in what the router says: its line is down (the provider or
/// the cable), it is on but does not respond, or it is connected and the provider passes nothing on.
pub fn down_cause(r: &Router, alive: bool) -> Option<&'static str> {
    match &r.wan {
        Some(w) if w.down() => Some("router.wan_down"),
        _ if !alive => Some("router.unresponsive"),
        Some(w) if w.connected() => Some("router.upstream_down"),
        _ => None,
    }
}

/// Root causes this module can report (every OS's internet rules have them).
pub const CAUSES: &[&str] =
    &["router.wan_down", "router.unresponsive", "router.upstream_down", "router.double_nat", "wlan.weak_signal", "wlan.crowded_channel", "dns.router_failed"];

fn summary(id: &str) -> &'static str {
    match id {
        "router.wan_down" => "The router says its connection to the internet provider is down.",
        "router.unresponsive" => "The router is on the network but does not respond.",
        "router.upstream_down" => "The router is connected to the internet provider, but nothing past it answers.",
        "router.double_nat" => "Two routers are chained one behind the other (double NAT).",
        "wlan.weak_signal" => "The WiFi signal here is weak.",
        "wlan.crowded_channel" => "Many nearby WiFi networks use the same channel as yours.",
        _ => "",
    }
}

fn info(r: &Router) -> Finding {
    let known = r.maker.is_some() || r.spoke();
    let s = if known { "The router was identified." } else { "The router shares no details about itself." };
    Finding::ok("router.info", Layer::Upstream, s, json!(r))
}

/// The internet is down past a router that answers on the local network: what the router says, as findings to put
/// before `internet.unreachable` (the walk takes the first failing one with a rule, so an exact cause wins).
pub fn down(bind: Bind, gw: Ipv4Addr, mac: Option<String>) -> Vec<Finding> {
    // Always a new look (never the cache): what the router says right now is the point.
    let r = fresh(bind, gw, mac);
    let alive = r.spoke() || answers(bind, gw);
    let mut out = vec![info(&r)];
    if let Some(id) = down_cause(&r, alive) {
        out.push(Finding::bad(id, Layer::Upstream, summary(id), json!({"router": r, "router_answers": alive})));
    }
    out
}

/// The configured DNS servers fail while public ones answer: when they are all the router, it is the router's
/// name lookup (its DNS relay) that is broken, not this computer's setting.
pub fn dns_cause(servers: &[Ipv4Addr], gw: Option<Ipv4Addr>) -> &'static str {
    if !servers.is_empty() && gw.is_some_and(|g| servers.iter().all(|s| *s == g)) { "dns.router_failed" } else { "dns.unreachable" }
}

/// The Wi-Fi as this computer sees it. Signals are 0-100 % (Windows' and NetworkManager's scale; macOS dBm via `pct`).
#[derive(Serialize, Deserialize, Debug, Default, Clone, PartialEq)]
pub struct Wifi {
    pub signal: u8,
    pub channel: Option<u32>,
    /// (channel, signal %) of every network in the last scan, this one included.
    pub nearby: Vec<(u32, u8)>,
}

/// dBm to the 0-100 % scale Windows uses (-100 dBm = 0, -50 dBm = 100).
pub fn pct(dbm: i64) -> u8 {
    (2 * (dbm + 100)).clamp(0, 100) as u8
}

/// Below -80 dBm Wi-Fi is unreliable (MetaGeek's RSSI guidance; docs/DESIGN.md).
const WEAK: u8 = 40;
/// Networks heard at least this strong compete for airtime.
const LOUD: u8 = 50;

/// Weak signal, else a crowded channel: on 2.4 GHz channels less than 5 apart overlap; on 5/6 GHz only the same one.
pub fn wifi_cause(w: &Wifi) -> Option<&'static str> {
    if w.signal < WEAK {
        return Some("wlan.weak_signal");
    }
    let ch = w.channel?;
    let narrow = ch <= 14;
    let near = |c: u32| if narrow { c <= 14 && c.abs_diff(ch) < 5 } else { c == ch };
    let n = w.nearby.iter().filter(|(c, s)| near(*c) && *s >= LOUD).count();
    // shortcut: fixed counts (this network's own access points included); tune with field data.
    (n >= if narrow { 6 } else { 4 }).then_some("wlan.crowded_channel")
}

fn private(ip: Ipv4Addr) -> bool {
    ip.is_private()
}

fn cgnat(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    o[0] == 100 && (64..128).contains(&o[1])
}

/// The internet works; what may still slow it or break games and calls: a weak or crowded Wi-Fi, two routers in a row.
/// The router part comes from the day's cache, or from the look `prefetch` started (then saved).
pub fn quality(bind: Bind, gw: Ipv4Addr, mac: Option<String>, wifi: Option<&Wifi>) -> Vec<Finding> {
    let (dir, key, now) = (crate::data_dir(), cache_key(gw, mac.as_deref()), now_secs());
    let r = cached(&dir, &key, now).unwrap_or_else(|| {
        let r = fresh(bind, gw, mac);
        store(&dir, &key, now, &r);
        r
    });
    let ext = r.wan.as_ref().and_then(|w| w.external_ip.as_deref()?.parse::<Ipv4Addr>().ok());
    let ev = json!({"router": r, "wifi": wifi, "wan_ip_private": ext.map(private), "wan_ip_cgnat": ext.map(cgnat)});
    let mut out = vec![Finding { evidence: ev.clone(), ..info(&r) }];
    if let Some(id) = wifi.and_then(wifi_cause) {
        out.push(Finding::bad(id, Layer::Association, summary(id), ev.clone()));
    }
    if ext.is_some_and(private) {
        out.push(Finding::bad("router.double_nat", Layer::Upstream, summary("router.double_nat"), ev));
    }
    out
}

#[cfg(test)]
mod tests;
