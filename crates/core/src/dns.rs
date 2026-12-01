//! Minimal DNS A query/answer codec, so lookups can go to a specific server
//! from a specific source IP (the Wi-Fi), bypassing the system resolver.

use std::net::Ipv4Addr;

pub fn query(id: u16, name: &str) -> Vec<u8> {
    let mut q = id.to_be_bytes().to_vec();
    q.extend_from_slice(&[0x01, 0x00, 0, 1, 0, 0, 0, 0, 0, 0]); // RD, 1 question
    for label in name.trim_end_matches('.').split('.') {
        q.push(label.len() as u8);
        q.extend_from_slice(label.as_bytes());
    }
    q.extend_from_slice(&[0, 0, 1, 0, 1]); // root, type A, class IN
    q
}

/// A records from a response, or an error naming the rcode / malformation.
pub fn parse_a(resp: &[u8], id: u16) -> Result<Vec<Ipv4Addr>, String> {
    let bad = || "malformed DNS response".to_string();
    if resp.len() < 12 || resp[0..2] != id.to_be_bytes() {
        return Err(bad());
    }
    let rcode = resp[3] & 0x0f;
    if rcode != 0 {
        return Err(format!("DNS error rcode {rcode}"));
    }
    let qd = u16::from_be_bytes([resp[4], resp[5]]);
    let an = u16::from_be_bytes([resp[6], resp[7]]);
    let mut p = 12;
    for _ in 0..qd {
        p = skip_name(resp, p).ok_or_else(bad)? + 4;
    }
    let mut out = vec![];
    for _ in 0..an {
        p = skip_name(resp, p).ok_or_else(bad)?;
        let h = resp.get(p..p + 10).ok_or_else(bad)?;
        let (ty, len) = (u16::from_be_bytes([h[0], h[1]]), u16::from_be_bytes([h[8], h[9]]) as usize);
        let data = resp.get(p + 10..p + 10 + len).ok_or_else(bad)?;
        if ty == 1 && len == 4 {
            out.push(Ipv4Addr::new(data[0], data[1], data[2], data[3]));
        }
        p += 10 + len;
    }
    Ok(out)
}

fn skip_name(b: &[u8], mut p: usize) -> Option<usize> {
    loop {
        let len = *b.get(p)?;
        match len {
            0 => return Some(p + 1),
            l if l & 0xc0 == 0xc0 => return Some(p + 2), // compression pointer ends the name
            l => p += 1 + l as usize,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_encoding() {
        let q = query(0xabcd, "www.msftconnecttest.com");
        assert_eq!(&q[..4], &[0xab, 0xcd, 1, 0]);
        assert_eq!(q[12], 3);
        assert_eq!(&q[13..16], b"www");
        assert_eq!(&q[q.len() - 5..], &[0, 0, 1, 0, 1]);
    }

    #[test]
    fn parses_cname_then_a_with_compression() {
        let mut r = query(7, "a.com");
        r[2] = 0x81;
        r[3] = 0x80;
        r[7] = 2; // 2 answers
        // CNAME a.com -> b.a.com (pointer to offset 12)
        r.extend_from_slice(&[0xc0, 12, 0, 5, 0, 1, 0, 0, 0, 60, 0, 4, 1, b'b', 0xc0, 12]);
        // A b.a.com -> 1.2.3.4
        r.extend_from_slice(&[0xc0, 0x1d, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4, 1, 2, 3, 4]);
        assert_eq!(parse_a(&r, 7).unwrap(), [Ipv4Addr::new(1, 2, 3, 4)]);
        assert!(parse_a(&r, 8).is_err());
        r[3] = 0x83; // NXDOMAIN
        assert!(parse_a(&r, 7).unwrap_err().contains("rcode 3"));
        assert!(parse_a(&r[..20], 7).is_err());
    }
}
