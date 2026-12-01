//! Sockets bound to the Wi-Fi source IP. Wi-Fi and Ethernet share a subnet in
//! the lab, and Windows' strong host model only routes a bound socket out of
//! the interface owning that IP, so these checks test Wi-Fi alone.

pub use crate::net::{dns_a, http_get, tcp};
use std::net::Ipv4Addr;

/// ARP for `dst` from `src`: proves the gateway is on-link and answering.
pub fn arp(dst: Ipv4Addr, src: Ipv4Addr) -> bool {
    mac(dst, src).is_some()
}

/// `dst`'s MAC (`aa:bb:..`) by ARP from `src`.
pub fn mac(dst: Ipv4Addr, src: Ipv4Addr) -> Option<String> {
    // ULONG[2], as SendARP wants it aligned.
    let mut buf = [0u32; 2];
    let mut len = 6u32;
    let rc = unsafe {
        windows::Win32::NetworkManagement::IpHelper::SendARP(
            u32::from_ne_bytes(dst.octets()),
            u32::from_ne_bytes(src.octets()),
            buf.as_mut_ptr() as _,
            &mut len,
        )
    };
    let bytes: Vec<u8> = buf.iter().flat_map(|w| w.to_ne_bytes()).collect();
    (rc == 0 && len > 0).then(|| bytes[..(len as usize).min(8)].iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(":"))
}
