//! Network checks shared by the OS backends: sockets bound to the probed interface's
//! source IP (and on Linux also to the device, since Linux routes by destination
//! only), plus the pure helpers for hosts-file and proxy checks.

use socket2::{Domain, Protocol, Socket, Type};
use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket};
use std::time::Duration;

/// Connectivity check target: plain HTTP, known body ("Microsoft Connect Test").
pub const PROBE_HOST: &str = "www.msftconnecttest.com";

/// The internet answers: the probe host takes a TCP connection (the same check as Windows' `online`). Linux, macOS.
pub fn online() -> bool {
    use std::net::ToSocketAddrs;
    (PROBE_HOST, 80)
        .to_socket_addrs()
        .ok()
        .and_then(|mut a| a.next())
        .is_some_and(|a| std::net::TcpStream::connect_timeout(&a, Duration::from_secs(3)).is_ok())
}

pub(crate) fn socket(ty: Type, proto: Protocol, src: Option<Ipv4Addr>, dev: Option<&str>) -> std::io::Result<Socket> {
    let s = Socket::new(Domain::IPV4, ty, Some(proto))?;
    // Best effort: SO_BINDTODEVICE may be refused to non-root on old kernels; the source IP bind still applies.
    #[cfg(target_os = "linux")]
    if let Some(d) = dev {
        let _ = s.bind_device(Some(d.as_bytes()));
    }
    #[cfg(not(target_os = "linux"))]
    let _ = dev;
    if let Some(ip) = src {
        s.bind(&SocketAddr::from((ip, 0)).into())?;
    }
    Ok(s)
}

pub fn dns_a(server: Ipv4Addr, src: Ipv4Addr, dev: Option<&str>, name: &str) -> Result<Vec<Ipv4Addr>, String> {
    let sock: UdpSocket = socket(Type::DGRAM, Protocol::UDP, Some(src), dev).map_err(|e| e.to_string())?.into();
    sock.set_read_timeout(Some(Duration::from_secs(2))).map_err(|e| e.to_string())?;
    let id = (std::process::id() as u16) ^ 0x5a5a;
    let q = crate::dns::query(id, name);
    let mut buf = [0u8; 1500];
    for _ in 0..2 {
        sock.send_to(&q, (server, 53)).map_err(|e| e.to_string())?;
        if let Ok((n, from)) = sock.recv_from(&mut buf) {
            if from.ip() == server {
                return crate::dns::parse_a(&buf[..n], id);
            }
        }
    }
    Err("no answer".into())
}

/// TCP connect from `src` (None = let the OS pick, for loopback targets).
pub fn tcp(dst: SocketAddrV4, src: Option<Ipv4Addr>, dev: Option<&str>, timeout: Duration) -> std::io::Result<Socket> {
    let s = socket(Type::STREAM, Protocol::TCP, src, dev)?;
    s.connect_timeout(&SocketAddr::V4(dst).into(), timeout)?;
    s.set_read_timeout(Some(timeout))?;
    s.set_write_timeout(Some(timeout))?;
    Ok(s)
}

/// GET http://host/path via `ip`, from `src`. Returns (status line, body).
pub fn http_get(ip: Ipv4Addr, src: Ipv4Addr, dev: Option<&str>, host: &str, path: &str) -> Result<(String, String), String> {
    http_get_head(ip, src, dev, host, path).map(|(head, body)| (head.lines().next().unwrap_or("").to_string(), body))
}

/// As `http_get`, with the whole head (status line and headers) in place of the status line.
pub fn http_get_head(ip: Ipv4Addr, src: Ipv4Addr, dev: Option<&str>, host: &str, path: &str) -> Result<(String, String), String> {
    let mut s = tcp(SocketAddrV4::new(ip, 80), Some(src), dev, Duration::from_secs(5)).map_err(|e| e.to_string())?;
    let req = format!("GET {path} HTTP/1.1\r\nHost: {host}\r\nUser-Agent: autoheal\r\nConnection: close\r\n\r\n");
    s.write_all(req.as_bytes()).map_err(|e| e.to_string())?;
    let mut resp = vec![];
    let mut buf = [0u8; 4096];
    loop {
        match s.read(&mut buf) {
            Ok(0) => break,
            Ok(n) if resp.len() < 65536 => resp.extend_from_slice(&buf[..n]),
            Ok(_) => break,
            Err(e) if resp.is_empty() => return Err(e.to_string()),
            Err(_) => break,
        }
    }
    let text = String::from_utf8_lossy(&resp);
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&*text, ""));
    Ok((head.to_string(), body.to_string()))
}

/// Where a redirect (3xx) sends the browser: its absolute `Location`, from a response head. Comes from the network, so
/// only a plain http(s) address of sane length passes.
pub fn redirect(head: &str) -> Option<String> {
    let mut lines = head.lines();
    lines.next()?.split_whitespace().nth(1).filter(|code| code.starts_with('3'))?;
    let url = lines.find_map(|l| l.split_once(':').filter(|(k, _)| k.trim().eq_ignore_ascii_case("location")).map(|(_, v)| v.trim().to_string()))?;
    let ok = (url.starts_with("http://") || url.starts_with("https://")) && url.len() <= 2048 && !url.chars().any(|c| c.is_control() || c.is_whitespace());
    ok.then_some(url)
}

pub fn same_subnet(a: Ipv4Addr, b: Ipv4Addr, len: u32) -> bool {
    let m = if len == 0 { 0 } else { u32::MAX << (32 - len.min(32)) };
    u32::from(a) & m == u32::from(b) & m
}

/// Domains whose hosts-file override breaks connectivity checks or common sites.
const GUARDED: &[&str] = &[
    "msftconnecttest.com", "msftncsi.com", "microsoft.com", "windows.com", "windowsupdate.com", "live.com", "bing.com",
    "google.com", "gstatic.com", "youtube.com", "facebook.com", "apple.com", "amazon.com", "cloudflare.com", "wikipedia.org",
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

pub fn proxy_targets(server: &str) -> Vec<String> {
    server
        .split(';')
        .filter_map(|p| {
            let p = p.rsplit('=').next()?.trim();
            let p = p.split("://").last()?;
            (!p.is_empty()).then(|| if p.contains(':') { p.to_string() } else { format!("{p}:80") })
        })
        .collect()
}

pub fn url_hostport(url: &str) -> Option<String> {
    let rest = url.split("://").nth(1)?;
    let hp = rest.split('/').next()?;
    Some(if hp.contains(':') { hp.into() } else { format!("{hp}:{}", if url.starts_with("https") { 443 } else { 80 }) })
}

/// A phone's hotspot, told by its name.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Hotspot {
    /// An iPhone's or iPad's Personal Hotspot: a Mac joins it with Wi-Fi and Bluetooth on (Instant Hotspot,
    /// support.apple.com/en-us/109321).
    Apple,
    Android,
}

/// The Wi-Fi network `ssid` is a phone's hotspot by its name: the device name the phone broadcasts, which people keep
/// ("iPhone", "Anna's iPhone", "iPhone di Anna", "美羊羊的iPhone16pro", "Galaxy A52", "AndroidAP_1234", "Pixel_5521").
/// shortcut: names only (a renamed hotspot is not found); macOS's own known-networks marker is root-only and undocumented.
pub fn phone_hotspot(ssid: &str) -> Option<Hotspot> {
    let s = ssid.to_lowercase();
    if s.contains("iphone") || s.contains("ipad") {
        return Some(Hotspot::Apple);
    }
    // Android makers' defaults start with the brand ("Galaxy S21 5G", "Pixel_5521", "Redmi Note 12").
    let first = s.split(|c: char| !c.is_alphanumeric()).find(|w| !w.is_empty()).unwrap_or("");
    (first.starts_with("androidap") || ["galaxy", "pixel", "redmi", "poco", "oneplus", "xiaomi"].contains(&first)).then_some(Hotspot::Android)
}

/// The network in use is a phone's hotspot (issue #34): the system's cost flag (`metered`: Some(true) metered, Some(false)
/// set unmetered, None when it can't tell), else the address a phone gives as gateway: 172.20.10.1 an iPhone's
/// Personal Hotspot, 192.168.43.x Android's older default. Weak hints: a home router may use them too.
pub fn on_hotspot(metered: Option<bool>, gateway: Option<std::net::Ipv4Addr>) -> Option<bool> {
    metered.or_else(|| gateway.map(|g| g == std::net::Ipv4Addr::new(172, 20, 10, 1) || g.octets()[..3] == [192, 168, 43]))
}

/// Windows' cost of the internet connection, as `"<NetworkCostType> <Roaming>"` (ConnectionProfile.GetConnectionCost):
/// Fixed, Variable or roaming is metered (a phone's hotspot Windows knows of, or one the user set metered). Unrestricted
/// is None: Windows' default for any Wi-Fi it isn't told about, iPhone hotspots included.
pub fn windows_metered(out: &str) -> Option<bool> {
    let mut w = out.split_whitespace();
    let (cost, roaming) = (w.next()?, w.next() == Some("True"));
    (roaming || cost == "Fixed" || cost == "Variable").then_some(true)
}

/// NetworkManager's GENERAL.METERED (`nmcli`, C locale): "yes" or "yes (guessed)" (an Android hotspot's DHCP hint, a
/// mobile modem) is metered, "no" set by the user is not, "no (guessed)" and "unknown" can't tell.
pub fn nm_metered(out: &str) -> Option<bool> {
    match out.trim() {
        "yes" | "yes (guessed)" => Some(true),
        "no" => Some(false),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hotspot_by_cost_then_gateway() {
        let ip = |s: &str| s.parse().ok();
        assert_eq!(on_hotspot(windows_metered("Variable False\r\n"), ip("192.168.1.1")), Some(true));
        assert_eq!(on_hotspot(windows_metered("Unrestricted True"), ip("192.168.1.1")), Some(true));
        assert_eq!(on_hotspot(windows_metered("Fixed False"), None), Some(true));
        // Unrestricted says nothing: the gateway decides, an iPhone's or an older Android's.
        assert_eq!(on_hotspot(windows_metered("Unrestricted False"), ip("192.168.1.1")), Some(false));
        assert_eq!(on_hotspot(windows_metered("Unrestricted False"), ip("172.20.10.1")), Some(true));
        assert_eq!(on_hotspot(windows_metered(""), ip("192.168.43.1")), Some(true));
        assert_eq!(on_hotspot(windows_metered("Unknown False"), None), None);
        assert_eq!(on_hotspot(nm_metered("yes (guessed)\n"), ip("10.0.0.1")), Some(true));
        assert_eq!(on_hotspot(nm_metered("yes"), None), Some(true));
        // The user's own "not metered" wins over the gateway.
        assert_eq!(on_hotspot(nm_metered("no"), ip("172.20.10.1")), Some(false));
        assert_eq!(on_hotspot(nm_metered("no (guessed)"), ip("172.20.10.1")), Some(true));
        assert_eq!(on_hotspot(nm_metered("unknown"), ip("192.168.178.1")), Some(false));
        assert_eq!(on_hotspot(nm_metered(""), None), None);
    }

    #[test]
    fn phone_hotspots_by_name() {
        for s in ["iPhone", "Anna's iPhone", "Annas iPhone", "iPhone di White", "iPhone von Anna", "iPhone Ciao bella ciao😀", "美羊羊的iPhone16pro", "iPad de Marie"] {
            assert_eq!(phone_hotspot(s), Some(Hotspot::Apple), "{s}");
        }
        for s in ["AndroidAP_1234", "AndroidAP", "Galaxy ", "Galaxy S21 5G", "Pixel_5521", "Redmi Note 12", "OnePlus 9"] {
            assert_eq!(phone_hotspot(s), Some(Hotspot::Android), "{s}");
        }
        for s in ["HomeWiFi-1234", "FRITZ!Box 5590 XX", "Cafe Galaxy", "GuestWiFi", "Samsung Anna ", "", "WIFIonICE"] {
            assert_eq!(phone_hotspot(s), None, "{s}");
        }
    }

    #[test]
    fn hosts_detection() {
        assert!(hijacked_line("10.0.0.1 www.msftconnecttest.com"));
        assert!(hijacked_line("0.0.0.0\tGoogle.com www.example.org"));
        assert!(!hijacked_line("# 1.2.3.4 www.msftconnecttest.com"));
        assert!(!hijacked_line("127.0.0.1 localhost"));
        assert!(!hijacked_line("0.0.0.0 ads.tracker.net"));
        assert!(!hijacked_line("1.2.3.4 notgoogle.com"));
    }

    #[test]
    fn proxy_parsing() {
        assert_eq!(proxy_targets("127.0.0.1:9"), ["127.0.0.1:9"]);
        assert_eq!(proxy_targets("http=p:8080;https=p:8443"), ["p:8080", "p:8443"]);
        assert_eq!(proxy_targets("proxy.local"), ["proxy.local:80"]);
        assert_eq!(url_hostport("http://wpad/wpad.dat").unwrap(), "wpad:80");
    }

    #[test]
    fn subnet() {
        let ip = |s: &str| s.parse::<Ipv4Addr>().unwrap();
        assert!(same_subnet(ip("192.168.1.50"), ip("192.168.1.1"), 24));
        assert!(!same_subnet(ip("10.9.9.9"), ip("192.168.1.1"), 24));
    }

    #[test]
    fn portal_redirect_target() {
        let head = "HTTP/1.1 302 Found\r\nServer: x\r\nlocation:  http://portal.example/login?mac=1 \r\nContent-Length: 0";
        assert_eq!(redirect(head).as_deref(), Some("http://portal.example/login?mac=1"));
        assert_eq!(redirect("HTTP/1.1 200 OK\r\nLocation: http://portal.example/"), None, "not a redirect");
        assert_eq!(redirect("HTTP/1.1 302 Found\r\nLocation: /login"), None, "relative: no address to give");
        assert_eq!(redirect("HTTP/1.1 302 Found\r\nLocation: javascript:alert(1)"), None);
        assert_eq!(redirect("HTTP/1.1 302 Found"), None);
        assert_eq!(redirect(""), None);
    }

    #[test]
    fn http_and_tcp_over_loopback() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let (mut c, _) = l.accept().unwrap();
            let mut b = [0u8; 512];
            let _ = c.read(&mut b);
            c.write_all(b"HTTP/1.1 200 OK\r\n\r\nMicrosoft Connect Test").unwrap();
        });
        let mut s = tcp(SocketAddrV4::new(Ipv4Addr::LOCALHOST, port), Some(Ipv4Addr::LOCALHOST), None, Duration::from_secs(2)).unwrap();
        s.write_all(b"GET / HTTP/1.1\r\n\r\n").unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).unwrap();
        assert!(out.ends_with("Microsoft Connect Test"));
    }
}
