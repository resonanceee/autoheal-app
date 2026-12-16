//! Sockets pinned to the Wi-Fi interface (IP_BOUND_IF) and its source IP. macOS uses the weak host
//! model, so a bound source address alone could still leave through a VPN or Ethernet; IP_BOUND_IF can't.

use socket2::{Domain, Protocol, Socket, Type};
use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::num::NonZeroU32;
use std::time::Duration;

/// Where a probe socket goes out: interface index + source IP, or None for the system's own routing.
#[derive(Clone, Copy, Debug)]
pub struct Via {
    pub ifindex: u32,
    pub src: Ipv4Addr,
}

pub fn ifindex(name: &str) -> Option<u32> {
    let c = std::ffi::CString::new(name).ok()?;
    let i = unsafe { libc::if_nametoindex(c.as_ptr()) };
    (i != 0).then_some(i)
}

pub(crate) fn socket(ty: Type, proto: Protocol, via: Option<Via>) -> std::io::Result<Socket> {
    let s = Socket::new(Domain::IPV4, ty, Some(proto))?;
    if let Some(v) = via {
        s.bind_device_by_index_v4(NonZeroU32::new(v.ifindex))?;
        s.bind(&SocketAddr::from((v.src, 0)).into())?;
    }
    Ok(s)
}

pub fn dns_a(server: Ipv4Addr, via: Option<Via>, name: &str) -> Result<Vec<Ipv4Addr>, String> {
    let s = socket(Type::DGRAM, Protocol::UDP, via).map_err(|e| e.to_string())?;
    s.set_read_timeout(Some(Duration::from_secs(2))).map_err(|e| e.to_string())?;
    let id = (std::process::id() as u16) ^ 0x5a5a;
    let q = crate::dns::query(id, name);
    let to = SocketAddr::from((server, 53)).into();
    let mut buf = [std::mem::MaybeUninit::<u8>::uninit(); 1500];
    for _ in 0..2 {
        s.send_to(&q, &to).map_err(|e| e.to_string())?;
        if let Ok((n, from)) = s.recv_from(&mut buf) {
            if from.as_socket_ipv4().is_some_and(|f| *f.ip() == server) {
                let bytes: Vec<u8> = buf[..n].iter().map(|b| unsafe { b.assume_init() }).collect();
                return crate::dns::parse_a(&bytes, id);
            }
        }
    }
    Err("no answer".into())
}

pub fn tcp(dst: SocketAddrV4, via: Option<Via>, timeout: Duration) -> std::io::Result<Socket> {
    let s = socket(Type::STREAM, Protocol::TCP, via)?;
    s.connect_timeout(&SocketAddr::V4(dst).into(), timeout)?;
    s.set_read_timeout(Some(timeout))?;
    s.set_write_timeout(Some(timeout))?;
    Ok(s)
}

/// Something answers at `ip` over this path: a TCP accept or a refusal (RST) both prove the host is up.
pub fn host_up(ip: Ipv4Addr, via: Option<Via>) -> bool {
    [80u16, 53, 443].iter().any(|p| match tcp(SocketAddrV4::new(ip, *p), via, Duration::from_secs(1)) {
        Ok(_) => true,
        Err(e) => e.kind() == std::io::ErrorKind::ConnectionRefused,
    })
}

/// GET http://host/path via `ip`. Returns (status line, body).
pub fn http_get(ip: Ipv4Addr, via: Option<Via>, host: &str, path: &str) -> Result<(String, String), String> {
    let mut s = tcp(SocketAddrV4::new(ip, 80), via, Duration::from_secs(5)).map_err(|e| e.to_string())?;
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
    let status = text.lines().next().unwrap_or("").to_string();
    let body = text.split_once("\r\n\r\n").map(|(_, b)| b.to_string()).unwrap_or_default();
    Ok((status, body))
}

/// Low Data Mode on the network this Mac uses now: Network.framework's current path `isConstrained` (support.apple.com
/// /102433; read only, nothing opened or changed). None without a usable path or an answer within two seconds.
pub fn low_data_mode() -> Option<bool> {
    path_flags().map(|(constrained, _)| constrained)
}

/// The network this Mac uses now is a phone's Personal Hotspot (or cellular): the current path's `isExpensive`
/// (`nw_path_is_expensive`, macOS 10.14+). Read only; None as for `low_data_mode`.
pub fn expensive() -> Option<bool> {
    path_flags().map(|(_, expensive)| expensive)
}

/// The current path's (isConstrained, isExpensive).
fn path_flags() -> Option<(bool, bool)> {
    use std::ffi::{c_char, c_void};
    #[link(name = "Network", kind = "framework")]
    unsafe extern "C" {
        fn nw_path_monitor_create() -> *mut c_void;
        fn nw_path_monitor_set_queue(monitor: *mut c_void, queue: *mut c_void);
        fn nw_path_monitor_set_update_handler(monitor: *mut c_void, handler: &block2::Block<dyn Fn(*mut c_void)>);
        fn nw_path_monitor_start(monitor: *mut c_void);
        fn nw_path_monitor_cancel(monitor: *mut c_void);
        fn nw_path_get_status(path: *mut c_void) -> i32;
        fn nw_path_is_constrained(path: *mut c_void) -> bool;
        fn nw_path_is_expensive(path: *mut c_void) -> bool;
        fn nw_release(obj: *mut c_void);
    }
    unsafe extern "C" {
        fn dispatch_queue_create(label: *const c_char, attr: *mut c_void) -> *mut c_void;
        fn dispatch_release(obj: *mut c_void);
    }
    const SATISFIED: i32 = 1; // nw_path_status_satisfied
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    // The first update is the current path; the path object lives only for the handler's call.
    let handler = block2::RcBlock::new(move |path: *mut c_void| {
        let _ = tx.try_send(unsafe { (nw_path_get_status(path) == SATISFIED).then(|| (nw_path_is_constrained(path), nw_path_is_expensive(path))) });
    });
    unsafe {
        let queue = dispatch_queue_create(c"app.autoheal.low-data".as_ptr(), std::ptr::null_mut());
        let monitor = nw_path_monitor_create();
        if queue.is_null() || monitor.is_null() {
            return None;
        }
        nw_path_monitor_set_queue(monitor, queue);
        nw_path_monitor_set_update_handler(monitor, &handler);
        nw_path_monitor_start(monitor);
        let r = rx.recv_timeout(Duration::from_secs(2)).ok().flatten();
        nw_path_monitor_cancel(monitor);
        nw_release(monitor);
        dispatch_release(queue);
        r
    }
}

#[cfg(test)]
mod low_data_tests {
    /// Reads without changing anything, and never holds a run up.
    #[test]
    fn low_data_mode_reads() {
        let t = std::time::Instant::now();
        let r = super::low_data_mode();
        assert!(t.elapsed() < std::time::Duration::from_secs(3), "{r:?}");
    }
}
