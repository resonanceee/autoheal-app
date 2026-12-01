//! Use detection: flag a problem when the user tries to use something that can't work, not only because a state
//! exists (WiFi may be off on purpose). The service decides "offline"; while it is, the OS watcher
//! (`win::dnswatch`, Microsoft-Windows-DNS-Client ETW) reports name lookups that failed, and these rules decide
//! whether one is a person trying to open a website: a web browser in a signed-in user's session. Findings and
//! the reasons for what is not detected (microphone, camera, a site blocked in the browser): docs/DESIGN.md.

use crate::quick::Flag;

/// The flag's key; `in_use`, so quick-check rounds never clear it. One per offline episode: the service raises it at
/// the first browser lookup that fails and clears it when the internet works again.
pub const INTERNET_TRIED: &str = "internet.tried_offline";

pub fn internet_tried(browser: &str) -> Flag {
    Flag {
        in_use: true,
        ..Flag::new(
            "internet",
            INTERNET_TRIED,
            &format!("{browser} can't reach the internet"),
            &format!("{browser} tried to open a website, but this computer isn't connected to the internet."),
        )
    }
}

/// A DNS-Client query status that means the name could not be looked up. Not failures: 0 (answered), 87 (logged for
/// a type A query next to a successful AAAA one, seen on 26200), and answers saying the name or record doesn't exist
/// (9003 NXDOMAIN, 9501 no records, 9701 record doesn't exist): a DNS server replied, so that is no sign of being
/// offline. Everything else (1460 timeout, 9852 no DNS servers, 1231/1232 unreachable, …) counts.
pub fn lookup_failed(status: u32) -> bool {
    !matches!(status, 0 | 87 | 9003 | 9501 | 9701)
}

/// The status of a Microsoft-Windows-DNS-Client event 3008 ("query completed") payload: QueryName (UTF-16LE,
/// NUL-terminated), QueryType u32, QueryOptions u64, QueryStatus u32, QueryResults. The name is skipped, never read.
pub fn completed_status(data: &[u8]) -> Option<u32> {
    let end = data.chunks_exact(2).position(|c| c == [0, 0])? * 2 + 2;
    let at = end + 4 + 8;
    Some(u32::from_le_bytes(data.get(at..at + 4)?.try_into().ok()?))
}

/// The web browser an executable is (by file name, as in `browsers::BROWSERS`), for the flag's text.
pub fn browser_of(image: &str) -> Option<&'static str> {
    let file = image.rsplit(['\\', '/']).next()?;
    crate::browsers::BROWSERS.iter().find(|b| b.exe.eq_ignore_ascii_case(file)).map(|b| b.name)
}

/// Whether a failed lookup is a person trying to reach a website: a browser in a user's session (session 0 is
/// services, Autoheal's own online check included).
pub fn is_attempt(session: u32, image: &str) -> Option<&'static str> {
    if session == 0 {
        return None;
    }
    browser_of(image)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn payload(name: &str, status: u32) -> Vec<u8> {
        let mut v: Vec<u8> = name.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect();
        v.extend(28u32.to_le_bytes());
        v.extend(0x2000_0000_0000u64.to_le_bytes());
        v.extend(status.to_le_bytes());
        v.extend("::1;".encode_utf16().chain([0]).flat_map(u16::to_le_bytes));
        v
    }

    #[test]
    fn reads_the_status_of_a_completed_query() {
        assert_eq!(completed_status(&payload("autoheal-ud-test.example.com", 1460)), Some(1460));
        assert_eq!(completed_status(&payload("", 0)), Some(0));
        assert_eq!(completed_status(&payload("a.b", 9852)[..10]), None, "truncated");
        assert_eq!(completed_status(&[b'a', 0, b'b']), None, "no terminator");
    }

    #[test]
    fn only_lookups_that_could_not_be_made_count() {
        assert!(lookup_failed(1460) && lookup_failed(9852) && lookup_failed(1231) && lookup_failed(11001));
        assert!(!lookup_failed(0) && !lookup_failed(87) && !lookup_failed(9003) && !lookup_failed(9501) && !lookup_failed(9701));
    }

    #[test]
    fn attempts_are_browsers_in_a_user_session() {
        let edge = r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe";
        assert_eq!(is_attempt(1, edge), Some("Microsoft Edge"));
        assert_eq!(is_attempt(2, r"C:\Users\a\AppData\Local\Google\Chrome\Application\CHROME.EXE"), Some("Google Chrome"));
        assert_eq!(is_attempt(0, edge), None, "session 0: services");
        assert_eq!(is_attempt(1, r"C:\Program Files (x86)\Microsoft\EdgeWebView\Application\1\msedgewebview2.exe"), None, "widgets and apps' web views");
        assert_eq!(is_attempt(1, r"C:\Windows\System32\curl.exe"), None);
    }

    #[test]
    fn the_flag_is_marked_in_use() {
        let f = internet_tried("Microsoft Edge");
        assert!(f.in_use);
        let v = serde_json::to_value(&f).unwrap();
        assert_eq!(v["in_use"], true);
        assert_eq!(v["root_cause"], INTERNET_TRIED);
        assert_eq!(v["title"], "Microsoft Edge can't reach the internet");
        assert!(serde_json::to_value(crate::quick::internet_down()).unwrap().get("in_use").is_none(), "state flags unchanged");
        for loc in ["it", "de", "ru"] {
            let mut t = v.clone();
            crate::i18n::localize(&mut t, crate::i18n::locale(loc));
            assert!(t["title"] != v["title"] && t["summary"] != v["summary"], "{loc}: {t}");
            assert!(t["title"].as_str().unwrap().contains("Microsoft Edge"), "{loc}: the browser's name stays");
        }
    }
}
