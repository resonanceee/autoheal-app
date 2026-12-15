use super::*;

/// The Vodafone Station's "Ereignisprotokoll" as the page reads (Technicolor-style DOCSIS entries, CGA6444VF manual
/// DMS3-CTC-25-593 v2.0 menus); MACs as the modem writes them.
pub const VODAFONE_LOG: &str = "15.12.2026 14:01:58 Critical (3) No Ranging Response received - T3 time-out;CM-MAC=a4:91:b1:22:33:44;CMTS-MAC=00:01:5c:aa:bb:cc;CM-QOS=1.1;CM-VER=3.1;
15.12.2026 14:02:30 Critical (3) Received Response to Broadcast Maintenance Request, But no Unicast Maintenance opportunities received - T4 time out;CM-MAC=a4:91:b1:22:33:44;CMTS-MAC=00:01:5c:aa:bb:cc;
15.12.2026 14:02:41 Critical (3) Cable Modem Reboot because of - T4 timeout
15.12.2026 14:05:12 Notice (6) Honoring MDD; IP provisioning mode = IPv6
15.12.2026 14:20:03 Warning (5) Wi-Fi client \"Lauras-iPhone\" connected 192.168.0.23
15.12.2026 14:31:10 Critical (3) SYNC Timing Synchronization failure - Failed to acquire QAM/QPSK symbol timing;CM-MAC=a4:91:b1:22:33:44;
15.12.2026 14:31:44 Critical (3) Cable Modem Reboot because of - Ranging Request Retries exhausted";

pub const FRITZ_LOG: &str = "15.12.26 14:02:11 Internetverbindung wurde getrennt.
15.12.26 14:02:12 DSL antwortet nicht (Keine DSL-Synchronisierung).
15.12.26 14:03:40 DSL ist verfügbar (DSL-Synchronisierung besteht mit 116800/40000 kbit/s).
15.12.26 14:03:55 Internetverbindung wurde erfolgreich hergestellt. IP-Adresse: 84.150.12.7, DNS-Server: 217.237.150.51 und 217.237.148.22
15.12.26 14:10:00 WLAN-Gerät angemeldet (5 GHz), 866 Mbit/s, PC-192-168-178-20, IP 192.168.178.20, MAC 3C:22:FB:01:02:03.
15.12.26 14:12:00 Radar wurde auf Kanal 52 erkannt, automatischer Kanalwechsel wegen Radar-Erkennung.";

pub const TIM_LOG: &str = "2026-12-15 14:02:05 [Error] GPON: LOS rilevato, perdita del segnale ottico
2026-12-15 14:02:09 [Warning] PPP: connessione WAN interrotta (LCP echo timeout)
2026-12-15 14:04:30 [Notice] PPP: connessione WAN stabilita, IP 151.38.2.9
2026-12-15 14:40:00 [Notice] Dispositivo name=Tablet-Salotto collegato";

#[test]
fn vodafone_cable_timeouts_and_restarts() {
    assert_eq!(model_of("Vodafone Station Status & Hilfe"), Some(Model::VodafoneStation));
    let e = parse(VODAFONE_LOG);
    let kinds: Vec<Kind> = e.iter().map(|e| e.kind).collect();
    assert_eq!(kinds, [Kind::CableTimeout, Kind::CableTimeout, Kind::CableTimeout, Kind::Restart, Kind::SyncLoss, Kind::CableTimeout, Kind::Restart], "{e:#?}");
    assert_eq!(e[1].code.as_deref(), Some("T4"));
    assert_eq!(e[0].at.as_deref(), Some("14:01"));
    let all = serde_json::to_string(&e).unwrap();
    assert!(!all.contains("a4:91") && !all.contains("00:01:5c") && !all.contains("Lauras") && !all.contains("192.168"), "redacted: {all}");
    let r = reading(Some(Model::VodafoneStation), &e, &[], &["14:02".into(), "14:31".into()]);
    assert_eq!(r.root_cause, "router_log.cable_restarts");
    assert!(r.summary.contains("cable line") && !r.summary.contains("T3") && !r.summary.contains("DOCSIS"), "plain words: {}", r.summary);
    assert!(r.steps[0].contains("T3 and T4") && r.steps[0].contains("14:01") && r.steps[1].contains("data output"), "{:?}", r.steps);
    assert!(r.evidence["near_watch_drops"].as_u64().unwrap() >= 4, "{}", r.evidence);
}

#[test]
fn fritzbox_dsl_resync_and_radar() {
    assert_eq!(model_of("FRITZ!Box 7590 AX"), Some(Model::FritzBox));
    let e = parse(FRITZ_LOG);
    let kinds: Vec<Kind> = e.iter().map(|e| e.kind).collect();
    assert_eq!(kinds, [Kind::LineDown, Kind::SyncLoss, Kind::LineUp, Kind::Radar], "{e:#?}");
    let all = serde_json::to_string(&e).unwrap();
    assert!(!all.contains("84.150") && !all.contains("217.237") && !all.contains("3C:22"), "{all}");
    let r = reading(Some(Model::FritzBox), &e, &[], &[]);
    assert_eq!(r.root_cause, "router_log.line");
    assert!(r.steps[0].starts_with("Tell your provider:") && r.steps[0].contains("14:02"), "{:?}", r.steps);
}

#[test]
fn tim_zte_fiber_light_lost() {
    assert_eq!(model_of("AGGPON"), Some(Model::TimZte));
    let e = parse(TIM_LOG);
    let kinds: Vec<Kind> = e.iter().map(|e| e.kind).collect();
    assert_eq!(kinds, [Kind::NoLight, Kind::LineDown, Kind::LineUp], "{e:#?}");
    let all = serde_json::to_string(&e).unwrap();
    assert!(!all.contains("151.38") && !all.contains("Tablet"), "{all}");
    let r = reading(Some(Model::TimZte), &e, &[], &[]);
    assert_eq!(r.root_cause, "router_log.fiber");
    assert!(r.steps[0].contains("light signal"), "{:?}", r.steps);
}

#[test]
fn german_los_is_no_lost_light_and_nothing_relevant_says_so() {
    assert!(parse("15.12.26 10:00 Es geht los mit der Telefonie").is_empty());
    let r = reading(None, &[], &[], &[]);
    assert_eq!(r.root_cause, "router_log.nothing");
    assert!(r.steps.is_empty());
}

#[test]
fn docsis_values_out_of_range() {
    let page = "Downstream\nKanal 1 | 602 MHz | 256QAM | -17.5 dBmV | MER 28.1 dB\nKanal 2 | 610 MHz | 256QAM | 3.2 dBmV | MER 38.9 dB\nUpstream\nKanal 1 | 51.2 MHz | 53.0 dBmV\nKanal 2 | 44.0 MHz | 45.5 dBmV";
    assert_eq!(docsis_out_of_range(page), ["Downstream power -17.5 dBmV", "SNR 28.1 dB", "Upstream power 53 dBmV"]);
}

#[test]
fn redaction() {
    assert_eq!(redact("Gerät \"Max PC\" an 192.168.0.5 (aa-bb-cc-dd-ee-ff)"), "Gerät [hidden] an [ip] ([mac])");
    assert_eq!(redact("host: laptop-max joined fe80::1c2b:3a4d"), "host [hidden] joined [ip]");
    assert_eq!(redact("14:02:11 T3 time-out"), "14:02:11 T3 time-out");
}

#[test]
fn texts_have_no_dash_separators() {
    for (m, log) in [(Model::VodafoneStation, VODAFONE_LOG), (Model::FritzBox, FRITZ_LOG), (Model::TimZte, TIM_LOG)] {
        let r = reading(Some(m), &parse(log), &[], &[]);
        for t in std::iter::once(&r.summary).chain(&r.steps) {
            assert!(!t.contains('—') && !t.contains(" – "), "{t}");
        }
    }
}
