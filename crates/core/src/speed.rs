//! The Wi-Fi speed check: latency and download speed, only when the user starts it (the internet check with the
//! `speed` answer, or Ask Autoheal's `wifi_speed`), never in the background. Against Cloudflare's speed test, a
//! documented endpoint (developers.cloudflare.com/network-quality/reference/measurement-endpoints, the one the
//! MIT-licensed @cloudflare/speedtest uses): anycast, so the nearest Cloudflare site, and it sees this computer's
//! address like any website does. Plain HTTP on the probed interface's own sockets (a `router::Bind`), so it measures
//! the Wi-Fi even when a cable is plugged in too; the bytes are counted, never kept. Bounded: at most `MAX_BYTES`, and
//! it stops as soon as one transfer took long enough to measure.

use crate::router::Bind;
use crate::{Finding, Layer};
use serde::Serialize;
use serde_json::json;
use socket2::{Protocol, Type};
use std::io::{Read, Write};
use std::net::{SocketAddr, SocketAddrV4, TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

/// A speed test server: its host and the download path the byte count follows.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Server {
    pub host: &'static str,
    pub path: &'static str,
}

/// Cloudflare's speed test first; Autoheal's own proxy (`GET /v1/speed` on api.autoheal.app, the same zero bytes)
/// only when Cloudflare fails. Until the proxy has the route it answers 404 and the run says the speed could
/// not be measured, as before.
pub const SERVERS: [Server; 2] =
    [Server { host: "speed.cloudflare.com", path: "/__down?bytes=" }, Server { host: "api.autoheal.app", path: "/v1/speed?bytes=" }];
/// Download sizes tried in turn: sizes of @cloudflare/speedtest's own sequence (the server refuses some others, e.g.
/// 15 MB, with 403), 10 MB twice so a fast line is read once TCP is up to speed. Cloudflare's own page can use 200 MB.
const STEPS: [u64; 4] = [100_000, 1_000_000, 10_000_000, 10_000_000];
pub const MAX_BYTES: u64 = 100_000 + 1_000_000 + 10_000_000 + 10_000_000;
// At most 25 MB of the user's data.
const _: () = assert!(MAX_BYTES <= 25_000_000);
/// A transfer this long measures the line well enough: no bigger one after it (@cloudflare/speedtest stops at 1 s too).
const ENOUGH: Duration = Duration::from_secs(1);
/// A transfer still running after this is cut and measured as far as it got (a very slow line).
const CUT: Duration = Duration::from_secs(8);
/// Latency samples (TCP handshakes: the network's round trip, no server time in it).
const PINGS: usize = 8;
const IO: Duration = Duration::from_secs(5);

/// What one measurement found.
#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct Speed {
    pub down_mbps: f64,
    /// Median round trip to the server.
    pub latency_ms: u32,
    /// Downloaded for the measurement.
    pub bytes: u64,
    /// The host measured against.
    pub server: &'static str,
}

/// Bits per second as Mbit/s, from `bytes` received in `d`.
pub fn mbps(bytes: u64, d: Duration) -> f64 {
    if d.is_zero() { 0.0 } else { bytes as f64 * 8.0 / d.as_secs_f64() / 1e6 }
}

/// A speed as people read it: whole Mbit/s from 10 up, one decimal below.
pub fn shown(mbps: f64) -> String {
    if mbps >= 10.0 { format!("{mbps:.0}") } else { format!("{mbps:.1}") }
}

fn median(mut v: Vec<Duration>) -> Option<Duration> {
    v.sort();
    v.get(v.len() / 2).copied()
}

fn connect(bind: Bind, to: SocketAddrV4) -> Result<TcpStream, String> {
    let s = bind(Type::STREAM, Protocol::TCP).map_err(|e| e.to_string())?;
    s.connect_timeout(&SocketAddr::from(to).into(), IO).map_err(|e| e.to_string())?;
    let _ = s.set_write_timeout(Some(IO));
    Ok(s.into())
}

/// One download of `n` bytes on the open connection: (body bytes received, bytes timed, time from the end of the
/// answer's head to the last byte). Bytes that came with the head are not timed: they arrived before the clock started.
fn download(s: &mut TcpStream, at: Server, n: u64) -> Result<(u64, u64, Duration), String> {
    s.write_all(format!("GET {}{n} HTTP/1.1\r\nHost: {}\r\nUser-Agent: Autoheal\r\nAccept-Encoding: identity\r\n\r\n", at.path, at.host).as_bytes()).map_err(|e| e.to_string())?;
    let (mut buf, mut head) = (vec![0u8; 64 * 1024], Vec::new());
    let start = Instant::now();
    // The head, and whatever part of the body came with it.
    let (end, len) = loop {
        let _ = s.set_read_timeout(Some(IO));
        let k = s.read(&mut buf).map_err(|e| e.to_string())?;
        if k == 0 {
            return Err("the server closed the connection".into());
        }
        head.extend_from_slice(&buf[..k]);
        if let Some(i) = head.windows(4).position(|w| w == b"\r\n\r\n") {
            let text = String::from_utf8_lossy(&head[..i]);
            if text.split_whitespace().nth(1) != Some("200") {
                return Err(format!("answer {}", text.lines().next().unwrap_or("")));
            }
            let len = crate::router::header(&text, "Content-Length").and_then(|v| v.parse::<u64>().ok()).ok_or("no Content-Length")?;
            break (i + 4, len);
        }
        if head.len() > 16 * 1024 || start.elapsed() > CUT {
            return Err("no answer".into());
        }
    };
    let early = ((head.len() - end) as u64).min(len);
    let mut left = len - early;
    let (t0, mut counted) = (Instant::now(), 0u64);
    while left > 0 {
        let Some(rest) = CUT.checked_sub(t0.elapsed()).filter(|d| !d.is_zero()) else { break };
        let _ = s.set_read_timeout(Some(rest.min(IO)));
        let want = left.min(buf.len() as u64) as usize;
        let k = match s.read(&mut buf[..want]) {
            Ok(0) => break,
            Ok(k) => k as u64,
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => break,
            Err(e) => return Err(e.to_string()),
        };
        counted += k;
        left -= k;
    }
    if left > 0 {
        // Cut short: the connection can't serve another request; the part that came still measures the line.
        let _ = s.shutdown(std::net::Shutdown::Both);
    }
    Ok((early + counted, counted, t0.elapsed()))
}

/// Latency, then downloads of growing size on one connection (so TCP's slow start is behind the bigger ones) until
/// one took `ENOUGH`. The speed is the best transfer's: small ones under-read a fast line.
pub fn measure_at(bind: Bind, at: Server, to: SocketAddrV4) -> Result<Speed, String> {
    let pings: Vec<Duration> = (0..PINGS)
        .filter_map(|_| {
            let t = Instant::now();
            connect(bind, to).ok().map(|_| t.elapsed())
        })
        .collect();
    let latency = median(pings).ok_or("the speed test server does not answer")?;
    let mut s = connect(bind, to)?;
    let (mut best, mut bytes) = (0.0f64, 0u64);
    for n in STEPS {
        if crate::cancelled() {
            break;
        }
        let (got, timed, took) = download(&mut s, at, n)?;
        bytes += got;
        best = best.max(mbps(timed, took));
        if took >= ENOUGH || got < n {
            break;
        }
    }
    // Round the latency up from the sub-millisecond loopback of tests and LANs.
    Ok(Speed { down_mbps: (best * 10.0).round() / 10.0, latency_ms: latency.as_millis().max(1) as u32, bytes, server: at.host })
}

/// A host's IPv4 address (the probes' sockets are IPv4; Cloudflare's anycast gives the nearest site).
fn v4(host: &str) -> Result<SocketAddrV4, String> {
    let mut addrs = (host, 80).to_socket_addrs().map_err(|e| e.to_string())?;
    addrs.find_map(|a| match a {
        SocketAddr::V4(v4) => Some(v4),
        SocketAddr::V6(_) => None,
    }).ok_or_else(|| "the speed test server's address was not found".into())
}

/// `measure_at` each of `servers` in turn until one measures; the errors of all when none does.
pub fn measure_with(bind: Bind, servers: &[Server], resolve: impl Fn(&str) -> Result<SocketAddrV4, String>) -> Result<Speed, String> {
    let mut errors = vec![];
    for at in servers {
        if crate::cancelled() {
            break;
        }
        match resolve(at.host).and_then(|to| measure_at(bind, *at, to)) {
            Ok(s) => return Ok(s),
            Err(e) => errors.push(format!("{}: {e}", at.host)),
        }
    }
    Err(if errors.is_empty() { "cancelled".into() } else { errors.join("; ") })
}

pub fn measure(bind: Bind) -> Result<Speed, String> {
    measure_with(bind, &SERVERS, v4)
}

/// On whatever network the system routes through (the phones: no interface to pin).
pub fn measure_default() -> Result<Speed, String> {
    measure(&|t, p| socket2::Socket::new(socket2::Domain::IPV4, t, Some(p)))
}

/// The answer key that asks the internet check to measure the speed too (the GUI's Wi-Fi speed, Ask Autoheal's tool).
pub const ASK: &str = "speed";

/// The speed check's finding from its measurement: always `ok` (a slow line is no fault of this computer); the numbers
/// are its evidence.
pub fn finding(m: &Result<Speed, String>) -> Finding {
    match m {
        Ok(s) => Finding::ok("speed.result", Layer::Upstream, &format!("Download {} Mbps, latency {} ms.", shown(s.down_mbps), s.latency_ms), json!(s)),
        Err(e) => Finding::ok("speed.result", Layer::Upstream, "The speed could not be measured.", json!({"error": e})),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use socket2::Socket;
    use std::net::{Ipv4Addr, TcpListener};

    fn plain(t: Type, p: Protocol) -> std::io::Result<Socket> {
        Socket::new(socket2::Domain::IPV4, t, Some(p))
    }

    /// A fake speed test server: answers each `GET /__down?bytes=N` on a connection with N bytes, `pause` between
    /// 100 kB pieces; records the requests.
    fn serve(pause: Duration) -> (SocketAddrV4, std::sync::mpsc::Receiver<String>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = match l.local_addr().unwrap() {
            SocketAddr::V4(a) => a,
            _ => unreachable!(),
        };
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for c in l.incoming() {
                let Ok(mut c) = c else { break };
                let tx = tx.clone();
                std::thread::spawn(move || {
                    let mut buf = [0u8; 4096];
                    loop {
                        let Ok(k) = c.read(&mut buf) else { return };
                        if k == 0 {
                            return;
                        }
                        let req = String::from_utf8_lossy(&buf[..k]).to_string();
                        let n: usize = req.split("bytes=").nth(1).and_then(|r| r.split(' ').next()?.parse().ok()).unwrap_or(0);
                        let _ = tx.send(req);
                        if c.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {n}\r\n\r\n").as_bytes()).is_err() {
                            return;
                        }
                        let piece = vec![0u8; 100_000];
                        let mut left = n;
                        while left > 0 {
                            std::thread::sleep(pause);
                            let m = left.min(piece.len());
                            if c.write_all(&piece[..m]).is_err() {
                                return;
                            }
                            left -= m;
                        }
                    }
                });
            }
        });
        (addr, rx)
    }

    #[test]
    fn numbers() {
        assert_eq!(mbps(1_000_000, Duration::from_secs(1)), 8.0);
        assert_eq!(mbps(5, Duration::ZERO), 0.0);
        assert_eq!((shown(85.36), shown(4.54), shown(0.04)), ("85".into(), "4.5".into(), "0.0".into()));
        assert_eq!(median(vec![Duration::from_millis(30), Duration::from_millis(10), Duration::from_millis(20)]), Some(Duration::from_millis(20)));
        assert_eq!(median(vec![]), None);
    }

    /// A fast line: every size once, on one connection, the requests Cloudflare documents, never more than MAX_BYTES.
    #[test]
    fn a_fast_line_takes_every_step_and_stays_in_budget() {
        let (addr, rx) = serve(Duration::ZERO);
        let s = measure_at(&plain, SERVERS[0], addr).unwrap();
        assert_eq!(s.bytes, MAX_BYTES, "{s:?}");
        assert!(s.down_mbps > 0.0 && s.latency_ms >= 1, "{s:?}");
        let reqs: Vec<String> = rx.try_iter().collect();
        assert_eq!(reqs.len(), STEPS.len());
        assert!(reqs[0].starts_with("GET /__down?bytes=100000 HTTP/1.1\r\nHost: speed.cloudflare.com\r\n"), "{}", reqs[0]);
    }

    /// A slow line: the first transfer already takes over a second, so nothing bigger follows.
    #[test]
    fn a_slow_line_stops_early() {
        let (addr, rx) = serve(Duration::from_millis(1100));
        let s = measure_at(&plain, SERVERS[0], addr).unwrap();
        assert!(s.bytes <= 100_000, "{s:?}");
        assert_eq!(rx.try_iter().count(), 1);
    }

    /// The real server (uses up to 21 MB): `cargo test -p autoheal-core speed -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn live() {
        let s = measure(&plain).unwrap();
        println!("{s:?}");
        assert!(s.down_mbps > 0.0 && s.bytes <= MAX_BYTES);
    }

    #[test]
    fn no_server_is_an_error_not_a_speed() {
        let free = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let e = measure_at(&plain, SERVERS[0], SocketAddrV4::new(Ipv4Addr::LOCALHOST, free)).unwrap_err();
        assert!(e.contains("does not answer"), "{e}");
    }

    /// Cloudflare down: the proxy's route measures instead, with its own path and host. Neither: both errors, no speed.
    #[test]
    fn the_proxy_only_when_cloudflare_fails() {
        let (addr, rx) = serve(Duration::ZERO);
        let dead = SocketAddrV4::new(Ipv4Addr::LOCALHOST, TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port());
        let s = measure_with(&plain, &SERVERS, |h| Ok(if h == "speed.cloudflare.com" { dead } else { addr })).unwrap();
        assert_eq!(s.server, "api.autoheal.app");
        assert!(rx.try_iter().next().unwrap().starts_with("GET /v1/speed?bytes=100000 HTTP/1.1\r\nHost: api.autoheal.app\r\n"));
        // Cloudflare answers: the proxy is never asked.
        let s = measure_with(&plain, &SERVERS, |h| if h == "speed.cloudflare.com" { Ok(addr) } else { Err("asked".into()) }).unwrap();
        assert_eq!(s.server, "speed.cloudflare.com");
        let e = measure_with(&plain, &SERVERS, |_| Ok(dead)).unwrap_err();
        assert!(e.contains("speed.cloudflare.com: ") && e.contains("; api.autoheal.app: "), "{e}");
    }

    /// The proxy without the route yet (a 404): an error, never a speed.
    #[test]
    fn a_missing_route_is_an_error() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = match l.local_addr().unwrap() {
            SocketAddr::V4(a) => a,
            _ => unreachable!(),
        };
        std::thread::spawn(move || {
            for mut c in l.incoming().flatten() {
                let mut buf = [0u8; 4096];
                let _ = c.read(&mut buf);
                let _ = c.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 2\r\n\r\n{}");
            }
        });
        let e = measure_at(&plain, SERVERS[1], addr).unwrap_err();
        assert!(e.contains("404"), "{e}");
    }
}
