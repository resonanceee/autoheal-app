//! The iPhone and the iPad: what an app may read there without private APIs (App Store guideline 2.5.1), through the
//! same rules engine and result shape as the Android rows. The network from Rust (`measure`: interfaces, a name
//! lookup, a server by its address, Apple's captive portal page), storage and battery from the app (`Phone`:
//! "storage", "battery"). Nothing here changes the device; every result says what was read and where in Settings the
//! rest is (rules/ios/*.toml, worded for the device the app runs on: "device"). No battery health: iOS does not show
//! it to apps (guideline 1.1.6, honest claims).

use crate::{Phone, Progress, fill, report};
use autoheal_core::engine::{Engine, Fix, Host, Probe, Rule, Rules};
use autoheal_core::journal::{Journal, Undo};
use autoheal_core::{Finding, Layer, Report, Status};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::LazyLock;
use std::time::Duration;

/// The rows the GUI shows on the iPhone and the iPad, in order.
pub const CATEGORIES: &[&str] = &["internet", "storage", "battery", "computer"];

/// The rules as the iPhone (`[0]`) and the iPad (`[1]`) read them, `{device}` and `{os}` filled in. The translations
/// keep both as placeholders, so one translated file covers both devices.
static RULES: LazyLock<[[Rules; 2]; 2]> = LazyLock::new(|| {
    [("iPhone", "iOS"), ("iPad", "iPadOS")].map(|(device, os)| {
        [include_str!("../../../rules/ios/internet.toml"), include_str!("../../../rules/ios/phone.toml")]
            .map(|t| Rules::parse(&t.replace("{device}", device).replace("{os}", os)).expect("rules/ios parse"))
    })
});

/// Whether the app runs on an iPad (UIDevice's model, the app's "device"); anything else reads as the iPhone.
pub fn ipad(phone: &dyn Phone) -> bool {
    phone.call("device", json!({})).is_ok_and(|d| d["model"].as_str().is_some_and(|m| m.starts_with("iPad")))
}

fn rules(ipad: bool) -> &'static [Rules; 2] {
    &RULES[ipad as usize]
}

fn rule(ipad: bool, id: &str) -> &'static Rule {
    rules(ipad).iter().find_map(|r| r.find(id)).unwrap_or_else(|| panic!("no rule {id} in rules/ios"))
}

fn text(ipad: bool, id: &str, vals: &[(&str, &str)]) -> String {
    fill(&rule(ipad, id).problem, vals)
}

fn line(ipad: bool, id: &str, ok: bool, layer: Layer, vals: &[(&str, &str)], evidence: Value) -> Finding {
    let summary = text(ipad, id, vals);
    if ok { Finding::ok(id, layer, &summary, evidence) } else { Finding::bad(id, layer, &summary, evidence) }
}

/// The network as the iPhone sees it right now (`measure`).
#[derive(Serialize, Deserialize, Default, Debug, Clone)]
#[serde(default)]
pub struct Net {
    /// "wifi" | "cellular" | "other" (the interface with an address); None: no network at all.
    pub transport: Option<String>,
    pub dns_ok: bool,
    /// A server on the internet answered by its address (TCP to 1.1.1.1:443 or 8.8.8.8:53).
    pub ip_ok: bool,
    /// captive.apple.com answered "Success" (what iOS itself asks).
    pub https_ok: bool,
    /// It answered something else: a sign-in page took the request.
    pub captive: bool,
}

const TIMEOUT: Duration = Duration::from_secs(4);

/// Reads the network now. Interface names as iOS uses them: en0 Wi-Fi, pdp_ip* mobile data.
pub fn measure() -> Net {
    use std::net::{TcpStream, ToSocketAddrs};
    let transport = transport_of(&interfaces());
    let reach = |a: &str| a.parse().is_ok_and(|a| TcpStream::connect_timeout(&a, TIMEOUT).is_ok());
    let dns_ok = ("www.apple.com", 443).to_socket_addrs().is_ok_and(|mut a| a.next().is_some());
    let ip_ok = reach("1.1.1.1:443") || reach("8.8.8.8:53");
    let http = ureq::Agent::config_builder().timeout_global(Some(TIMEOUT)).max_redirects(0).max_redirects_will_error(false).http_status_as_error(false).build().new_agent();
    let page = http.get("http://captive.apple.com/hotspot-detect.html").call().ok().and_then(|mut r| r.body_mut().read_to_string().ok());
    let https_ok = page.as_deref().is_some_and(|p| p.contains("Success"));
    Net { transport: transport.map(String::from).or_else(|| (ip_ok || dns_ok).then(|| "other".into())), dns_ok, ip_ok, https_ok, captive: page.is_some() && !https_ok }
}

/// iOS keeps mobile data (pdp_ip*, listed before en0) up with an address while on Wi-Fi, and routes over Wi-Fi then.
fn transport_of(names: &[String]) -> Option<&'static str> {
    if names.iter().any(|n| n == "en0") {
        Some("wifi")
    } else if names.iter().any(|n| n.starts_with("pdp_ip")) {
        Some("cellular")
    } else {
        None
    }
}

/// Names of the interfaces that have a routable address (not loopback, not IPv6 link-local).
#[cfg(not(unix))]
fn interfaces() -> Vec<String> {
    vec![] // the iPhone build is unix; this only lets `cargo test --workspace` build on Windows
}

/// Names of the interfaces that have a routable address (not loopback, not IPv6 link-local).
#[cfg(unix)]
fn interfaces() -> Vec<String> {
    let mut out = vec![];
    let mut head: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: getifaddrs fills `head` with a list we only read, then hand back to freeifaddrs once.
    unsafe {
        if libc::getifaddrs(&mut head) != 0 {
            return out;
        }
        let mut p = head;
        while let Some(i) = p.as_ref() {
            p = i.ifa_next;
            let Some(a) = i.ifa_addr.as_ref() else { continue };
            let up = i.ifa_flags & (libc::IFF_UP as u32) != 0 && i.ifa_flags & (libc::IFF_LOOPBACK as u32) == 0;
            let routable = match a.sa_family as i32 {
                libc::AF_INET => true,
                libc::AF_INET6 => {
                    let b = (*(i.ifa_addr as *const libc::sockaddr_in6)).sin6_addr.s6_addr;
                    !(b[0] == 0xfe && b[1] & 0xc0 == 0x80)
                }
                _ => false,
            };
            if up && routable {
                out.push(std::ffi::CStr::from_ptr(i.ifa_name).to_string_lossy().into_owned());
            }
        }
        libc::freeifaddrs(head);
    }
    out
}

/// `(free, total)` bytes of the volume holding `path` (the app's data folder: the iPhone's user volume).
// shortcut: statvfs leaves out space iOS can purge, so Settings may show more free; upgrade to NSURL's
// volumeAvailableCapacityForImportantUsage if testers report the gap.
#[cfg(not(unix))]
pub fn disk(_path: &std::path::Path) -> Option<(u64, u64)> {
    None
}

#[cfg(unix)]
pub fn disk(path: &std::path::Path) -> Option<(u64, u64)> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    // SAFETY: a zeroed statvfs is a valid out-parameter; statvfs only writes into it.
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    (unsafe { libc::statvfs(c.as_ptr(), &mut s) } == 0).then(|| (s.f_bavail as u64 * s.f_frsize as u64, s.f_blocks as u64 * s.f_frsize as u64))
}

struct Ctx<'a> {
    phone: &'a dyn Phone,
    net: Net,
    params: &'a Value,
    ipad: bool,
}

impl Host for Ctx<'_> {
    fn undo(&mut self, _: &Undo) -> Result<(), String> {
        Err("nothing to undo on iOS".into())
    }
    fn answer(&self, kind: &str) -> Option<String> {
        crate::answer(self.params, kind).map(String::from)
    }
    fn answering(&self) -> bool {
        self.params["answer"].as_object().is_some_and(|a| a.keys().any(|k| k != autoheal_core::speed::ASK))
    }
}

fn read(ctx: &mut Ctx) -> Vec<Finding> {
    if let Some(n) = ctx.phone.call("snapshot", json!({})).ok().and_then(|v| serde_json::from_value(v).ok()) {
        ctx.net = n;
    }
    link(&ctx.net, ctx.ipad)
}

pub fn link(n: &Net, ipad: bool) -> Vec<Finding> {
    let ev = json!({"transport": n.transport});
    match n.transport.as_deref() {
        None => vec![line(ipad, "net.offline", false, Layer::Association, &[], ev)],
        Some("wifi") => vec![line(ipad, "net.wifi", true, Layer::Association, &[], ev.clone()), line(ipad, "ip.ok", true, Layer::Ip, &[], ev)],
        Some("cellular") => vec![line(ipad, "net.cellular", true, Layer::Association, &[], ev.clone()), line(ipad, "ip.ok", true, Layer::Ip, &[], ev)],
        Some(_) => vec![line(ipad, "ip.ok", true, Layer::Ip, &[], ev)],
    }
}

pub fn dns(n: &Net, ipad: bool) -> Vec<Finding> {
    if n.transport.is_none() {
        return vec![];
    }
    let mut out = vec![];
    if n.ip_ok {
        out.push(line(ipad, "internet.by_ip", true, Layer::Dns, &[], json!({})));
    }
    if n.dns_ok {
        out.push(line(ipad, "dns.ok", true, Layer::Dns, &[], json!({})));
    } else if n.ip_ok {
        out.push(line(ipad, "dns.unreachable", false, Layer::Dns, &[], json!({"servers": "network"})));
    }
    out
}

pub fn upstream(n: &Net, ipad: bool) -> Vec<Finding> {
    if n.transport.is_none() {
        return vec![];
    }
    if n.captive {
        return vec![line(ipad, "internet.captive_portal", false, Layer::Upstream, &[], json!({}))];
    }
    if n.https_ok {
        return vec![line(ipad, "internet.ok", true, Layer::Upstream, &[], json!({}))];
    }
    let id = if n.transport.as_deref() == Some("cellular") { "internet.unreachable_mobile" } else { "internet.unreachable" };
    vec![line(ipad, id, false, Layer::Upstream, &[], json!({}))]
}

fn speed(ctx: &mut Ctx) -> Vec<Finding> {
    if ctx.answer(autoheal_core::speed::ASK).is_none() || !ctx.net.https_ok {
        return vec![];
    }
    vec![autoheal_core::speed::finding(&autoheal_core::speed::measure_default())]
}

pub fn internet(phone: &dyn Phone, params: &Value, run_id: &str, progress: Progress) -> Report {
    let mut ctx = Ctx { phone, net: Net::default(), params, ipad: ipad(phone) };
    let probes: [Probe<Ctx>; 4] = [
        Probe { name: "link", description: "Checking the connection to the network", run: read },
        Probe { name: "dns", description: "Checking that website names are found", run: |c| dns(&c.net, c.ipad) },
        Probe { name: "internet", description: "Checking that websites open", run: |c| upstream(&c.net, c.ipad) },
        Probe { name: "speed", description: "Measuring the internet speed", run: speed },
    ];
    let fixes: [Fix<Ctx>; 0] = [];
    let engine = Engine { rules: &rules(ctx.ipad)[0], probes: &probes, fixes: &fixes };
    engine.fix(&mut ctx, run_id, &mut Journal::new(run_id, None), progress)
}

#[derive(Deserialize)]
struct Storage {
    free: u64,
    total: u64,
}

pub fn storage(phone: &dyn Phone, locale: &str) -> Report {
    let s: Storage = match phone.call("storage", json!({})).and_then(|v| serde_json::from_value(v).map_err(|e| e.to_string())) {
        Ok(s) => s,
        Err(e) => {
            let mut r = report("storage", Status::Failed, "Autoheal could not fix this automatically.".into());
            r.details = format!("storage: {e}");
            return r;
        }
    };
    let vals = [("free", crate::size(s.free, locale)), ("total", crate::size(s.total, locale))];
    let vals: Vec<(&str, &str)> = vals.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let ev = json!({"free": s.free, "total": s.total});
    let low = s.free < s.total / 10 || s.free < 2_000_000_000;
    let ipad = ipad(phone);
    let mut r = if low {
        let mut r = report("storage", Status::NeedsUser, text(ipad, "storage.low", &vals));
        r.root_cause = Some("storage.low".into());
        r.steps_for_user = rule(ipad, "storage.low").steps.clone();
        r
    } else {
        let mut r = report("storage", Status::Healthy, rules(ipad)[1].healthy.clone());
        r.tips = rules(ipad)[1].healthy_tips.clone();
        r
    };
    r.findings = vec![line(ipad, if low { "storage.low" } else { "storage.free" }, !low, Layer::Local, &vals, ev)];
    r
}

/// `battery`: `{level: 0.0..1.0 or -1 when unknown, state: 0 unknown | 1 unplugged | 2 charging | 3 full}`, UIDevice's.
pub fn battery(phone: &dyn Phone) -> Report {
    let ipad = ipad(phone);
    let b = phone.call("battery", json!({})).unwrap_or_default();
    let level = b["level"].as_f64().filter(|l| (0.0..=1.0).contains(l)).map(|l| (l * 100.0).round().to_string());
    let finding = match &level {
        Some(l) if matches!(b["state"].as_i64(), Some(2 | 3)) => line(ipad, "battery.charging", true, Layer::Local, &[("level", l)], b.clone()),
        Some(l) => line(ipad, "battery.level", true, Layer::Local, &[("level", l)], b.clone()),
        None => line(ipad, "battery.unknown", true, Layer::Local, &[], b.clone()),
    };
    // The charge is the heading; the step says where iOS keeps the battery's health (no app can read it). Only recent
    // iPads show it at all (support.apple.com/117759).
    let mut r = report("battery", Status::NeedsUser, finding.summary.clone());
    r.steps_for_user = rule(ipad, if ipad { "battery.read_ipad" } else { "battery.read" }).steps.clone();
    r.findings = vec![finding];
    r
}

/// How to check this iPhone or iPad more deeply from a Mac (Autoheal's read-only check over USB).
pub fn computer(phone: &dyn Phone) -> Report {
    let ipad = ipad(phone);
    let mut r = report("computer", Status::NeedsUser, text(ipad, "computer.deeper", &[]));
    r.steps_for_user = rule(ipad, "computer.deeper").steps.clone();
    r
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::FakePhone;

    fn diagnose(n: Net) -> Report {
        let phone = FakePhone::with(&[("snapshot", serde_json::to_value(&n).unwrap())]);
        internet(&phone, &json!({}), "t", &mut |_, _| {})
    }

    #[test]
    fn wifi_wins_over_mobile_data_listed_first() {
        let n = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(transport_of(&n(&["pdp_ip0", "en0"])), Some("wifi"));
        assert_eq!(transport_of(&n(&["pdp_ip0", "utun0"])), Some("cellular"));
        assert_eq!(transport_of(&n(&["utun0"])), None);
    }

    #[test]
    fn network_verdicts() {
        let ok = Net { transport: Some("wifi".into()), dns_ok: true, ip_ok: true, https_ok: true, captive: false };
        assert_eq!(diagnose(ok.clone()).status, Status::Healthy);
        let cases = [
            (Net { transport: None, ..Default::default() }, "net.offline"),
            (Net { dns_ok: false, ..ok.clone() }, "dns.unreachable"),
            (Net { https_ok: false, captive: true, ..ok.clone() }, "internet.captive_portal"),
            (Net { dns_ok: false, ip_ok: false, https_ok: false, ..ok.clone() }, "internet.unreachable"),
            (Net { transport: Some("cellular".into()), dns_ok: false, ip_ok: false, https_ok: false, captive: false }, "internet.unreachable_mobile"),
        ];
        for (n, id) in cases {
            let r = diagnose(n);
            assert_eq!(r.root_cause.as_deref(), Some(id), "{r:?}");
            assert_ne!(r.status, Status::Healthy);
            assert!(!r.summary.contains("{device}") && !r.findings.iter().any(|f| f.summary.contains("{device}")), "{r:?}");
        }
    }

    #[test]
    fn storage_and_battery_say_only_what_ios_shows() {
        let full = FakePhone::with(&[("storage", json!({"free": 1_000_000_000u64, "total": 64_000_000_000u64}))]);
        let r = storage(&full, "en");
        assert_eq!((r.status, r.root_cause.as_deref()), (Status::NeedsUser, Some("storage.low")));
        assert!(r.steps_for_user[0].contains("iPhone Storage"));
        let roomy = FakePhone::with(&[("storage", json!({"free": 30_000_000_000u64, "total": 64_000_000_000u64}))]);
        assert_eq!(storage(&roomy, "en").status, Status::Healthy);

        let r = battery(&FakePhone::with(&[("battery", json!({"level": 0.54, "state": 2}))]));
        assert_eq!(r.findings[0].summary, "The battery is at 54% and charging.");
        assert!(!r.summary.contains("health is good") && r.steps_for_user[0].contains("Battery Health"));
        let r = battery(&FakePhone::with(&[("battery", json!({"level": -1.0, "state": 0}))]));
        assert_eq!(r.findings[0].id, "battery.unknown");
        assert_eq!(r.findings[0].summary, "iOS does not say how charged the battery is.");
    }

    /// The iPad (issue #66): its own name and Settings paths, translated through the same files as the iPhone's.
    #[test]
    fn the_ipad_is_named_as_an_ipad() {
        let ipad = |pairs: &[(&str, Value)]| FakePhone::with(&[pairs, &[("device", json!({"model": "iPad", "os": "iPadOS"}))]].concat());
        let r = storage(&ipad(&[("storage", json!({"free": 1_000_000_000u64, "total": 64_000_000_000u64}))]), "en");
        assert!(r.summary.starts_with("The iPad is almost full") && r.steps_for_user[0].contains("General, then iPad Storage"), "{r:?}");
        let tr = |s: &str, l| autoheal_core::i18n::tr(s, l);
        assert!(tr(&r.steps_for_user[0], "de").contains("iPad-Speicher") && tr(&r.summary, "it").starts_with("L'iPad è quasi pieno"));
        let r = storage(&ipad(&[("storage", json!({"free": 30_000_000_000u64, "total": 64_000_000_000u64}))]), "en");
        assert!(r.tips[0].contains("iPad Storage") && tr(&r.tips[0], "ru").contains("«Хранилище iPad»"), "{r:?}");

        let r = battery(&ipad(&[("battery", json!({"level": -1.0, "state": 0}))]));
        assert_eq!(r.findings[0].summary, "iPadOS does not say how charged the battery is.");
        assert!(r.steps_for_user[0].contains("recent iPad models only"), "{r:?}");
        assert!(tr(&r.steps_for_user[0], "de").starts_with("Batteriezustand, nur auf neueren iPad-Modellen"));

        let r = computer(&ipad(&[]));
        assert!(r.steps_for_user.iter().all(|s| !s.contains("iPhone")) && r.steps_for_user[1].contains("the iPad"), "{r:?}");
        let r = internet(&ipad(&[("snapshot", serde_json::to_value(Net { transport: Some("wifi".into()), dns_ok: true, ..Default::default() }).unwrap())]), &json!({}), "t", &mut |_, _| {});
        assert_eq!(r.root_cause.as_deref(), Some("internet.unreachable"));
        assert!(r.findings.iter().any(|f| f.summary == "The iPad is connected to Wi-Fi."), "{r:?}");
        assert_eq!(tr("The iPad is connected to Wi-Fi.", "de"), "Das iPad ist mit dem WLAN verbunden.");
        // The iPhone keeps its texts.
        assert_eq!(tr("The iPhone is connected to Wi-Fi.", "de"), "Das iPhone ist mit dem WLAN verbunden.");
        assert_eq!(text(false, "net.wifi", &[]), "The iPhone is connected to Wi-Fi.");
    }

    #[test]
    #[cfg(unix)]
    fn measure_runs_on_this_host() {
        // No network assumptions: it must only come back, with a transport when it reached something.
        let n = measure();
        assert!(!(n.ip_ok || n.dns_ok) || n.transport.is_some());
        let (free, total) = disk(std::path::Path::new("/")).unwrap();
        assert!(free <= total && total > 0);
    }
}
