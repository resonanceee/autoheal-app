use super::*;
use std::net::TcpListener;

/// Shaped like an ISP router's answer (ExampleNet Router X1, 192.168.1.1) to an M-SEARCH.
const ISP_SSDP: &str = "HTTP/1.1 200 OK\r\nCACHE-CONTROL: max-age=1800\r\nDATE: Sun, 29 Nov 2026 08:06:52 GMT\r\nEXT:\r\nLOCATION: http://192.168.1.1:52869/MGD.xml\r\nSECURELOCATION.UPNP.ORG: https://192.168.1.1:52443/MGD.xml\r\nOPT: \"http://schemas.upnp.org/upnp/1/0/\"; ns=01\r\n01-NLS: 00000000-0000-1000-8000-000000000001\r\nSERVER: Linux, UPnP/1.0, Portable SDK for UPnP devices/2.0\r\nX-User-Agent: examplenet\r\nST: upnp:rootdevice\r\nUSN: uuid:00000000-0000-1000-8000-0012bf000001::upnp:rootdevice\r\n\r\n";

/// The ExampleNet router's admin page <title>, as it sends it (every character a numeric entity).
const ISP_TITLE: &str = "<html><head><meta charset=\"utf-8\" />\n<title>&#82;&#111;&#117;&#116;&#101;&#114;&#32;&#88;&#49;</title></head>";

/// IGD v1 description in the shape of a FRITZ!Box igddesc.xml (root -> WANDevice -> WANConnectionDevice).
const IGD: &str = r#"<?xml version="1.0"?>
<root xmlns="urn:schemas-upnp-org:device-1-0"><specVersion><major>1</major><minor>0</minor></specVersion>
<device><deviceType>urn:schemas-upnp-org:device:InternetGatewayDevice:1</deviceType>
<friendlyName>FRITZ!Box 7590</friendlyName><manufacturer>AVM Berlin</manufacturer>
<modelName>FRITZ!Box 7590</modelName><modelNumber>avm</modelNumber>
<serviceList><service><serviceType>urn:schemas-any-com:service:Any:1</serviceType><controlURL>/igdupnp/control/any</controlURL></service></serviceList>
<deviceList><device><deviceType>urn:schemas-upnp-org:device:WANDevice:1</deviceType><friendlyName>WANDevice - FRITZ!Box 7590</friendlyName>
<serviceList><service><serviceType>urn:schemas-upnp-org:service:WANCommonInterfaceConfig:1</serviceType><serviceId>urn:upnp-org:serviceId:WANCommonIFC1</serviceId>
<controlURL>/igdupnp/control/WANCommonIFC1</controlURL><eventSubURL>/igdupnp/control/WANCommonIFC1</eventSubURL><SCPDURL>/igdicfgSCPD.xml</SCPDURL></service></serviceList>
<deviceList><device><deviceType>urn:schemas-upnp-org:device:WANConnectionDevice:1</deviceType>
<serviceList><service><serviceType>urn:schemas-upnp-org:service:WANIPConnection:1</serviceType><controlURL>/igdupnp/control/WANIPConn1</controlURL></service></serviceList>
</device></deviceList></device></deviceList></device></root>"#;

fn resp(args: &str) -> String {
    format!("<?xml version=\"1.0\"?>\n<s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\"><s:Body><u:XResponse xmlns:u=\"urn:x\">{args}</u:XResponse></s:Body></s:Envelope>")
}

fn args(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
}

#[test]
fn ssdp_answers_and_urls() {
    let r = ssdp_reply(ISP_SSDP).unwrap();
    assert_eq!(r.location, "http://192.168.1.1:52869/MGD.xml");
    assert_eq!(r.server, "Linux, UPnP/1.0, Portable SDK for UPnP devices/2.0");
    assert_eq!(ssdp_reply("NOTIFY * HTTP/1.1\r\nLOCATION: x\r\n\r\n"), None);
    let gw = Ipv4Addr::new(192, 168, 1, 1);
    assert_eq!(split_url(&r.location, gw), Some((52869, "/MGD.xml".into())));
    assert_eq!(split_url("http://192.168.1.1/", gw), Some((80, "/".into())));
    assert_eq!(split_url("http://192.168.1.66:80/x.xml", gw), None, "another host");
    assert_eq!(split_url("https://192.168.1.1:52443/MGD.xml", gw), None);
    assert_eq!(split_url("http://evil.example/x", gw), None);
}

#[test]
fn description_fields_and_services() {
    let d = parse_description(IGD);
    assert_eq!(d.device_type.as_deref(), Some("urn:schemas-upnp-org:device:InternetGatewayDevice:1"));
    assert_eq!((d.manufacturer.as_deref(), d.model_name.as_deref()), (Some("AVM Berlin"), Some("FRITZ!Box 7590")));
    assert_eq!(d.services.len(), 3);
    assert!(Query::LinkProperties.serves(&d.services[1].0) && !Query::LinkProperties.serves(&d.services[2].0));
    assert!(Query::StatusInfo.serves(&d.services[2].0) && Query::ExternalIp.serves("urn:schemas-upnp-org:service:WANPPPConnection:1"));
    assert!(Query::StatusInfo.serves("urn:schemas-upnp-org:service:WANIPConnection:2"));
    assert!(!Query::StatusInfo.serves("urn:schemas-any-com:service:Any:1"));
    let gw = Ipv4Addr::new(192, 168, 1, 1);
    assert_eq!(control_url(&Device { port: 49000, ..d.clone() }, "/igdupnp/control/WANIPConn1", gw), Some((49000, "/igdupnp/control/WANIPConn1".into())));
    let v1 = Device { port: 80, url_base: Some("http://192.168.1.1:5431/".into()), ..Device::default() };
    assert_eq!(control_url(&v1, "uuid:abc/WANIPConnection:1", gw), Some((5431, "/uuid:abc/WANIPConnection:1".into())), "UPnP 1.0 URLBase");
    assert_eq!(control_url(&v1, "http://192.168.1.1:5000/ctl", gw), Some((5000, "/ctl".into())));
    assert_eq!(control_url(&Device { url_base: Some("http://10.0.0.9/".into()), ..Device::default() }, "/x", gw), None, "a URLBase elsewhere");
}

#[test]
fn text_helpers() {
    assert_eq!(title(ISP_TITLE).as_deref(), Some("Router X1"));
    assert_eq!(title("<TITLE>\n  FRITZ!Box  </TITLE>").as_deref(), Some("FRITZ!Box"));
    assert_eq!(title("<title></title>"), None);
    assert_eq!(unescape("a &amp; b &lt;c&gt; &#x41;&#66; &bogus; & x"), "a & b <c> AB &bogus; & x");
    assert_eq!(dechunk("4\r\nWiki\r\n5;x=1\r\npedia\r\n0\r\n\r\n"), "Wikipedia");
    assert_eq!(header("HTTP/1.1 200 OK\r\nserver: mini\r\n", "Server").as_deref(), Some("mini"));
    let a = out_args(&resp("<NewConnectionStatus>Connected</NewConnectionStatus><NewLastConnectionError>ERROR_NONE</NewLastConnectionError><NewUptime>3600</NewUptime><NewEmpty/>"));
    assert_eq!(a, args(&[("NewConnectionStatus", "Connected"), ("NewLastConnectionError", "ERROR_NONE"), ("NewUptime", "3600")]));
}

#[test]
fn makers_by_oui() {
    assert_eq!(maker("00:12:bf:00:00:01"), Some("Arcadyan"), "an ISP router's maker");
    assert_eq!(maker("00-12-BF-00-00-01"), Some("Arcadyan"));
    assert_eq!(maker("0:4:e:0:0:1"), Some("AVM"), "macOS arp drops leading zeros");
    assert_eq!(maker("00:04:0e:00:00:01"), Some("AVM"));
    assert_eq!(maker("02:12:bf:00:00:01"), None, "locally administered");
    assert_eq!(maker("00:00:00:00:00:00"), None);
    assert_eq!(maker("zz"), None);
}

#[test]
fn soap_requests_are_get_actions_only() {
    for q in [Query::StatusInfo, Query::ExternalIp, Query::LinkProperties] {
        assert!(q.action().starts_with("Get"), "{q:?}");
        let r = soap_request(Ipv4Addr::new(192, 168, 1, 1), 49000, "/igdupnp/control/WANIPConn1", "urn:schemas-upnp-org:service:WANIPConnection:1", q);
        assert!(r.starts_with("POST /igdupnp/control/WANIPConn1 HTTP/1.1\r\n"));
        assert!(r.contains(&format!("SOAPAction: \"urn:schemas-upnp-org:service:WANIPConnection:1#{}\"", q.action())));
        let body = r.split_once("\r\n\r\n").unwrap().1;
        assert!(r.contains(&format!("Content-Length: {}\r\n", body.len())));
    }
}

#[test]
fn wan_status_from_igd_answers() {
    let up = wan_of(
        &[args(&[("NewConnectionStatus", "Unconfigured")]), args(&[("NewConnectionStatus", "Connected"), ("NewUptime", "86400"), ("NewLastConnectionError", "ERROR_NONE")])],
        &[args(&[("NewExternalIPAddress", "")]), args(&[("NewExternalIPAddress", "93.40.1.2")])],
        &[args(&[("NewPhysicalLinkStatus", "Up"), ("NewWANAccessType", "DSL"), ("NewLayer1DownstreamMaxBitRate", "100000000")])],
    )
    .unwrap();
    assert!(up.connected() && !up.down(), "the connected one of IP and PPP");
    assert_eq!((up.external_ip.as_deref(), up.uptime_s, up.last_error.as_deref(), up.down_bps), (Some("93.40.1.2"), Some(86400), None, Some(100_000_000)));
    let line_down = wan_of(&[args(&[("NewConnectionStatus", "Connected")])], &[], &[args(&[("NewPhysicalLinkStatus", "Down")])]).unwrap();
    assert!(line_down.down() && !line_down.connected(), "the DSL line is down even if the session is still listed");
    let ppp_down = wan_of(&[args(&[("NewConnectionStatus", "Disconnected"), ("NewLastConnectionError", "ERROR_AUTHENTICATION_FAILURE")])], &[], &[]).unwrap();
    assert!(ppp_down.down());
    assert_eq!(ppp_down.last_error.as_deref(), Some("ERROR_AUTHENTICATION_FAILURE"));
    assert_eq!(wan_of(&[], &[], &[]), None, "no IGD");
}

#[test]
fn down_causes() {
    let with = |status: &str| Router { wan: wan_of(&[args(&[("NewConnectionStatus", status)])], &[], &[]), admin_status: Some("HTTP/1.1 200 OK".into()), ..Router::default() };
    assert_eq!(down_cause(&with("Disconnected"), true), Some("router.wan_down"));
    assert_eq!(down_cause(&with("Connecting"), true), Some("router.wan_down"));
    assert_eq!(down_cause(&with("Connected"), true), Some("router.upstream_down"));
    // The ExampleNet router: no IGD, an admin page; nothing more exact than "the internet is down".
    let isp = Router { admin_status: Some("HTTP/1.1 200 OK".into()), admin_title: Some("Router X1".into()), ..Router::default() };
    assert_eq!(down_cause(&isp, true), None);
    assert_eq!(down_cause(&Router::default(), false), Some("router.unresponsive"));
    assert_eq!(down_cause(&with("Disconnected"), false), Some("router.wan_down"), "its own word first");
}

#[test]
fn dns_cause_names_the_router_only_when_it_is_the_server() {
    let gw = Ipv4Addr::new(192, 168, 1, 1);
    assert_eq!(dns_cause(&[gw], Some(gw)), "dns.router_failed");
    assert_eq!(dns_cause(&[gw, gw], Some(gw)), "dns.router_failed");
    assert_eq!(dns_cause(&[gw, Ipv4Addr::new(100, 100, 100, 100)], Some(gw)), "dns.unreachable");
    assert_eq!(dns_cause(&[], Some(gw)), "dns.unreachable");
    assert_eq!(dns_cause(&[gw], None), "dns.unreachable");
}

#[test]
fn wifi_causes() {
    assert_eq!(pct(-50), 100);
    assert_eq!(pct(-80), 40);
    assert_eq!(pct(-120), 0);
    let w = |signal, channel, nearby: &[(u32, u8)]| Wifi {
        signal,
        channel,
        nearby: nearby.iter().map(|&(channel, signal)| Bss { channel, signal, ..Bss::default() }).collect(),
        ..Wifi::default()
    };
    assert_eq!(wifi_cause(&w(30, Some(6), &[]), false), Some("wlan.weak_signal"));
    assert_eq!(wifi_cause(&w(pct(-80), Some(6), &[]), false), None, "-80 dBm still counts as usable");
    let busy = [(6, 80), (6, 60), (4, 55), (8, 70), (9, 50), (2, 90), (11, 99), (1, 30)];
    assert_eq!(wifi_cause(&w(70, Some(6), &busy), false), Some("wlan.crowded_channel"), "6 loud ones within 4 channels");
    assert_eq!(wifi_cause(&w(70, Some(1), &busy), false), None, "2.4 GHz channel 1 overlaps only 2..4 here");
    assert_eq!(wifi_cause(&w(70, Some(36), &[(36, 60), (36, 70), (36, 80), (40, 90)]), false), None);
    assert_eq!(wifi_cause(&w(70, Some(36), &[(36, 60), (36, 70), (36, 80), (36, 90)]), false), Some("wlan.crowded_channel"));
    assert_eq!(wifi_cause(&w(70, None, &busy), false), None, "channel unknown");
}

/// Slow for the line: under half of what the router reports for it, else under 25 Mbps. Never a slow line's own speed.
#[test]
fn slow_for_the_line() {
    assert!(slow(40.0, Some(100_000_000)) && !slow(60.0, Some(100_000_000)));
    assert!(!slow(18.0, Some(20_000_000)), "a 20 Mbps DSL measured at 18 is the line, not the WiFi");
    assert!(slow(300.0, Some(1_000_000_000)));
    assert!(slow(24.9, None) && !slow(25.0, None) && !slow(80.0, None));
    assert!(slow(10.0, Some(0)), "a router reporting 0 tells nothing: the absolute bar");
}

#[test]
fn bands_and_channels() {
    assert_eq!((Band::of_mhz(2437), Band::channel(2437)), (Some(Band::G2), Some(6)));
    assert_eq!(Band::channel(2484), Some(14));
    assert_eq!((Band::of_mhz(5200), Band::channel(5200)), (Some(Band::G5), Some(40)));
    assert_eq!((Band::of_mhz(5955), Band::channel(5955)), (Some(Band::G6), Some(1)), "6 GHz channel 1 is not 2.4 GHz channel 1");
    assert_eq!(Band::of_mhz(60_000), None);
    assert_eq!(serde_json::to_value(Band::G2).unwrap(), "2.4");
    assert_eq!(mac_bytes("34:FC:B9:00:00:12"), Some([0x34, 0xfc, 0xb9, 0x00, 0x00, 0x12]));
    assert_eq!(mac_bytes("0:4:e:1:2:3"), Some([0, 4, 0xe, 1, 2, 3]));
    assert_eq!(mac_bytes("34:FC:B9"), None);
    assert!(same_router(&[0x50, 0xc7, 0xbf, 1, 2, 0x10], &[0x50, 0xc7, 0xbf, 1, 2, 0x0f]), "TP-Link style: last byte apart");
    assert!(same_router(&[0x78, 0x8a, 0x20, 1, 2, 3], &[0x7a, 0x8a, 0x20, 1, 2, 3]), "locally administered twin");
    assert!(!same_router(&[0x50, 0xc7, 0xbf, 1, 2, 3], &[0x50, 0xc7, 0xbf, 1, 9, 3]), "another device of the same maker");
}

/// "On 2.4 GHz, the router also has 5 GHz": by the same name, or by a BSSID next to this one with a name of its own.
#[test]
fn the_routers_faster_band() {
    let own = [0xf0, 0x1b, 0x24, 0x00, 0x00, 0xd1];
    let bss = |channel, mhz, signal, bssid: [u8; 6], ssid: &str| Bss { channel, band: Band::of_mhz(mhz), signal, bssid: Some(bssid), ssid: Some(ssid.into()) };
    let other = |last| [0x00, 0x11, 0x22, 0x33, 0x44, last];
    let mut w = Wifi { signal: 70, channel: Some(6), band: Some(Band::G2), bssid: Some(own), ssid: Some("Casa".into()), ..Wifi::default() };
    let neighbours: Vec<Bss> = (0..6).map(|i| bss(6, 2437, 60 + i, other(i), "Vicino")).collect();
    w.nearby = [vec![bss(6, 2437, 70, own, "Casa")], neighbours].concat();
    assert_eq!(wifi_cause(&w, false), Some("wlan.crowded_channel"), "no 5 GHz of its own heard");

    // Its own name on 5 GHz ("Casa-5G"), a BSSID one apart.
    w.nearby.push(bss(36, 5180, 62, [0xf0, 0x1b, 0x24, 0x00, 0x00, 0xd2], "Casa-5G"));
    let s = seen(&w);
    assert_eq!((s.crowd, s.crowded), (7, true));
    assert_eq!(s.faster, Some(Faster { band: Band::G5, channel: 36, signal: 62, same_name: false, name: Some("Casa-5G".into()) }));
    assert_eq!(wifi_cause(&w, false), Some("wlan.use_5ghz"), "crowded: the one step that helps, before crowding");
    // The same home with the neighbours gone: an uncrowded 2.4 GHz gets the 5 GHz step only when measured slow.
    let calm = Wifi { nearby: w.nearby.iter().filter(|b| b.ssid.as_deref() != Some("Vicino")).cloned().collect(), ..w.clone() };
    assert_eq!((seen(&calm).crowded, wifi_cause(&calm, false)), (false, None), "fast or not measured: nothing");
    assert_eq!(wifi_cause(&calm, true), Some("wlan.use_5ghz"));

    // The same name on 5 GHz too (band steering): it wins, nothing to switch to.
    w.nearby.push(bss(44, 5220, 55, other(0x40), "Casa"));
    assert_eq!(seen(&w).faster.map(|f| (f.same_name, f.channel, f.name)), Some((true, 44, None)));
    assert_eq!(wifi_cause(&w, false), Some("wlan.stuck_24ghz"));

    // Too faint here, a neighbour's 5 GHz, a hidden name, or already on 5 GHz: nothing.
    let mut faint = w.clone();
    faint.nearby.retain(|b| b.band == Some(Band::G2));
    faint.nearby.push(bss(36, 5180, 45, [0xf0, 0x1b, 0x24, 0x00, 0x00, 0xd2], "Casa-5G"));
    faint.nearby.push(bss(40, 5200, 90, other(9), "Vicino-5G"));
    faint.nearby.push(bss(48, 5240, 90, [0xf0, 0x1b, 0x24, 0x00, 0x00, 0xd3], ""));
    assert_eq!(seen(&faint).faster, None);
    let on5 = Wifi { band: Some(Band::G5), channel: Some(36), ..w.clone() };
    assert_eq!(seen(&on5).faster, None);
    // No names or BSSIDs (macOS without Location): no claim about the router, crowding still counts.
    let blind = Wifi { bssid: None, ssid: None, nearby: w.nearby.iter().map(|b| Bss { bssid: None, ssid: None, ..b.clone() }).collect(), ..w.clone() };
    assert_eq!(wifi_cause(&blind, false), Some("wlan.crowded_channel"));
    // Weak beats everything.
    assert_eq!(wifi_cause(&Wifi { signal: 30, ..w.clone() }, false), Some("wlan.weak_signal"));
    // Names and BSSIDs never reach reports or the AI.
    let ev = serde_json::to_string(&w).unwrap();
    assert!(!ev.contains("Casa") && !ev.contains("bssid"), "{ev}");
    assert!(serde_json::to_string(&seen(&w)).unwrap().contains("\"same_name\":true"));
}

/// macOS without Location: CoreWLAN's cached scan on a real Mac, as (channel, signal):
/// the router's five names on channel 44 are one radio, so channel 44 is not crowded.
#[test]
fn a_scan_without_bssids_counts_one_radio_per_channel_and_signal() {
    let scan = [
        (1, 64), (6, 24), (6, 24), (6, 62), (9, 96), (10, 16), (11, 54), (12, 20), (12, 38), (44, 76), (44, 76), (44, 76), (44, 76), (44, 76),
        (52, 36), (52, 36), (52, 36), (52, 36), (52, 36), (100, 12), (100, 12), (100, 12), (100, 12), (100, 12), (100, 38),
    ];
    let band = |c: u32| Some(if c <= 14 { Band::G2 } else { Band::G5 });
    let nearby = radios(scan.iter().map(|&(channel, signal)| Bss { channel, band: band(channel), signal, ..Bss::default() }).collect());
    assert_eq!(nearby.len(), 12);
    let w = Wifi { signal: 80, channel: Some(44), band: Some(Band::G5), nearby, ..Wifi::default() };
    assert_eq!((seen(&w).crowd, wifi_cause(&w, false)), (1, None));
}

/// Windows: WlanGetNetworkBssList rows (name, BSSID, link quality, kHz). The connected BSSID's row gives channel and
/// band; the guest name on the same radio counts once.
#[test]
fn wifi_from_a_windows_scan() {
    let own = [0xf0, 0x1b, 0x24, 0x00, 0x00, 0xd1];
    let rows: Vec<ScanRow> = vec![
        ("HomeWiFi-1234".into(), own, 74, 2_437_000),
        ("HomeWiFi-1234-guest".into(), [0xf0, 0x1b, 0x24, 0x00, 0x00, 0xd5], 74, 2_437_000),
        ("HomeWiFi-1234-5GHz".into(), [0xf0, 0x1b, 0x24, 0x00, 0x00, 0xd2], 66, 5_180_000),
        ("Vodafone-A1".into(), [0x00, 0x11, 0x22, 0x33, 0x44, 0x01], 58, 2_412_000),
        ("odd".into(), [0x00, 0x11, 0x22, 0x33, 0x44, 0x99], 58, 900_000),
    ];
    let w = wifi_of_scan(80, Some(own), &rows);
    assert_eq!((w.signal, w.channel, w.band, w.ssid.as_deref()), (80, Some(6), Some(Band::G2), Some("HomeWiFi-1234")));
    assert_eq!(w.nearby.iter().map(|b| (b.channel, b.signal)).collect::<Vec<_>>(), [(6, 74), (36, 66), (1, 58)]);
    assert_eq!((wifi_cause(&w, false), wifi_cause(&w, true)), (None, Some("wlan.use_5ghz")), "not crowded: only when slow");
    // Connected BSSID missing from the scan: the signal still counts, no channel to judge crowding by.
    let w = wifi_of_scan(30, None, &rows);
    assert_eq!((w.channel, wifi_cause(&w, false)), (None, Some("wlan.weak_signal")));
    assert_eq!(wifi_cause(&wifi_of_scan(80, None, &[]), false), None);
}

#[test]
fn every_os_has_a_rule_for_every_cause() {
    for (os, text) in [
        ("windows", include_str!("../../../../rules/internet.toml")),
        ("macos", include_str!("../../../../rules/macos/internet.toml")),
        ("linux", include_str!("../../../../rules/linux/internet.toml")),
    ] {
        let rules = crate::engine::Rules::parse(text).unwrap();
        for id in CAUSES {
            let r = rules.find(id).unwrap_or_else(|| panic!("{os}: no rule for {id}"));
            assert!(!r.title.is_empty() && !r.steps.is_empty(), "{os}: {id} needs a title and steps");
            // `requires`: not_your_fault's proof, or what makes an advisory only a note (the internet works).
            assert!(r.requires.is_empty() || r.status == crate::Status::NotYourFault || r.advisory, "{os}: {id}");
        }
        // An exact router cause sits where `internet.unreachable` would: it needs the same proof the computer is fine.
        for id in ["router.wan_down", "router.unresponsive", "router.upstream_down"] {
            assert!(rules.find(id).unwrap().requires.contains(&"ip.gateway".to_string()), "{os}: {id}");
        }
        // The router's other band: advice only, its name filled in from the evidence.
        for id in ["wlan.use_5ghz", "wlan.stuck_24ghz"] {
            let r = rules.find(id).unwrap().filled(&serde_json::json!({"name": "Casa-5G"}));
            assert!(r.advisory && r.fixes.is_empty(), "{os}: {id}");
            assert!([&r.problem, &r.title].into_iter().chain(&r.steps).all(|t| !t.contains('{')), "{os}: {id}");
        }
        assert!(rules.find("wlan.use_5ghz").unwrap().filled(&serde_json::json!({"name": "Casa-5G"})).steps[0].contains("\"Casa-5G\""));
        let (rf, du) = (rules.find("dns.router_failed").unwrap(), rules.find("dns.unreachable").unwrap());
        assert_eq!((&rf.fixes, &rf.maybe_deliberate_if), (&du.fixes, &du.maybe_deliberate_if), "{os}: hand-typed DNS is only flagged, like dns.unreachable");
    }
    for id in CAUSES.iter().filter(|i| !i.starts_with("dns.")) {
        assert!(!summary(id).is_empty(), "{id}");
    }
}

#[test]
fn a_look_is_cached_a_day_per_router() {
    let dir = std::env::temp_dir().join(format!("autoheal-router-{}", std::process::id()));
    let r = Router { maker: Some("Arcadyan".into()), admin_title: Some("Router X1".into()), ..Router::default() };
    let key = cache_key(Ipv4Addr::new(192, 168, 1, 1), Some("00:12:BF:00:00:01"));
    assert_eq!(cached(&dir, &key, 1000), None, "nothing saved yet");
    store(&dir, &key, 1000, &r);
    assert_eq!(cached(&dir, "00:12:bf:00:00:01", 1000 + 3600), Some(r), "same router, an hour later");
    assert_eq!(cached(&dir, &key, 1000 + CACHE_FOR), None, "a day later: look again");
    assert_eq!(cached(&dir, "00:04:0e:00:00:01", 1001), None, "another router");
    assert_eq!(cache_key(Ipv4Addr::new(10, 0, 0, 1), None), "10.0.0.1");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn wan_addresses() {
    assert!(private(Ipv4Addr::new(192, 168, 0, 10)) && !private(Ipv4Addr::new(93, 40, 1, 2)));
    assert!(cgnat(Ipv4Addr::new(100, 64, 0, 1)) && cgnat(Ipv4Addr::new(100, 127, 255, 1)) && !cgnat(Ipv4Addr::new(100, 128, 0, 1)));
}

/// A fake router on loopback: answers one request with `body`, hands back what it was sent.
fn serve(body: String) -> (u16, std::thread::JoinHandle<String>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let h = std::thread::spawn(move || {
        let (mut c, _) = l.accept().unwrap();
        let mut req = vec![0u8; 4096];
        let n = c.read(&mut req).unwrap();
        // Chunked, as some UPnP stacks answer HTTP/1.1.
        let chunked = format!("{:x}\r\n{body}\r\n0\r\n\r\n", body.len());
        c.write_all(format!("HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nContent-Type: text/xml\r\n\r\n{chunked}").as_bytes()).unwrap();
        String::from_utf8_lossy(&req[..n]).into_owned()
    });
    (port, h)
}

fn plain(t: Type, p: Protocol) -> std::io::Result<Socket> {
    Socket::new(socket2::Domain::IPV4, t, Some(p))
}

#[test]
fn queries_go_to_the_router_and_parse_its_answer() {
    let lo = Ipv4Addr::LOCALHOST;
    let (port, h) = serve(resp("<NewPhysicalLinkStatus>Down</NewPhysicalLinkStatus><NewWANAccessType>DSL</NewWANAccessType>"));
    let d = Device { port, ..parse_description(IGD) };
    let got = query(&plain, lo, &d, Query::LinkProperties);
    let req = h.join().unwrap();
    assert!(req.contains("SOAPAction: \"urn:schemas-upnp-org:service:WANCommonInterfaceConfig:1#GetCommonLinkProperties\""), "{req}");
    assert!(req.starts_with("POST /igdupnp/control/WANCommonIFC1 HTTP/1.1"));
    assert_eq!(got, [args(&[("NewPhysicalLinkStatus", "Down"), ("NewWANAccessType", "DSL")])]);
    assert!(wan_of(&[], &[], &got).unwrap().down());
    // A control URL on another host is never called.
    let elsewhere = Device { services: vec![("urn:schemas-upnp-org:service:WANIPConnection:1".into(), "http://10.9.9.9:1/x".into())], ..Device::default() };
    assert!(query(&plain, lo, &elsewhere, Query::StatusInfo).is_empty());
    // Windows retries a refused SYN for about 2 s before connect fails: 1 s timed out there.
    assert!(tcp_answers(&plain, lo, port, Duration::from_secs(5)), "a refusal on a closed port proves the host is up");
}
