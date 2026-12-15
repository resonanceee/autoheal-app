//! CoreWLAN. Since macOS 14, SSID/BSSID come back nil unless the calling *app* has Location
//! authorization (CWInterface.h / CWNetwork.h notes), and a root daemon can't get it. So nothing here
//! decides on an SSID: power, interface mode and signal are not gated; the preferred-network list comes
//! from `networksetup`, which still shows names.

use objc2::rc::Retained;
use crate::router::{Band, Bss, Wifi, mac_bytes, pct, radios};
use objc2_core_wlan::{CWChannel, CWChannelBand, CWInterface, CWInterfaceMode, CWWiFiClient};
use objc2_foundation::NSString;
use serde::Serialize;

#[derive(Serialize, Debug, Clone)]
pub struct Info {
    pub name: String,
    pub power_on: bool,
    /// Associated as a client (kCWInterfaceModeStation).
    pub associated: bool,
    pub rssi: i64,
    pub security: i64,
    /// False when the OS hides the network name from this process (Location gate) while associated.
    pub ssid_visible: bool,
}

fn iface(name: Option<&str>) -> Option<Retained<CWInterface>> {
    unsafe {
        let c = CWWiFiClient::sharedWiFiClient();
        match name {
            Some(n) => c.interfaceWithName(Some(&NSString::from_str(n))),
            None => c.interface(),
        }
    }
    .filter(|i| unsafe { i.interfaceName() }.is_some())
}

/// The Wi-Fi interface (`name`, or the default one) and its state; None if the Mac has no such Wi-Fi interface.
pub fn info(name: Option<&str>) -> Option<Info> {
    let i = iface(name)?;
    unsafe {
        let associated = i.interfaceMode() == CWInterfaceMode::Station;
        Some(Info {
            name: i.interfaceName()?.to_string(),
            power_on: i.powerOn(),
            associated,
            rssi: i.rssiValue() as i64,
            security: i.security().0 as i64,
            ssid_visible: !associated || i.ssid().is_some(),
        })
    }
}

fn band(c: &CWChannel) -> Option<Band> {
    match unsafe { c.channelBand() } {
        CWChannelBand::Band2GHz => Some(Band::G2),
        CWChannelBand::Band5GHz => Some(Band::G5),
        CWChannelBand::Band6GHz => Some(Band::G6),
        _ => None,
    }
}

/// Signal, channel, band and the last scan's networks. Channel, band and signal need no Location; names and BSSIDs
/// come back nil without it (a root daemon never has it), and then no claim about the router's other band is made.
/// Passive: CoreWLAN's cached scan, no new one. None when not associated.
pub fn radio(name: &str) -> Option<Wifi> {
    let i = iface(Some(name))?;
    unsafe {
        if i.interfaceMode() != CWInterfaceMode::Station {
            return None;
        }
        let text = |s: Option<Retained<NSString>>| s.map(|s| s.to_string());
        let nearby = radios(
            i.cachedScanResults()
            .map(|set| {
                set.iter()
                    .filter_map(|n| {
                        let c = n.wlanChannel()?;
                        let bssid = text(n.bssid()).as_deref().and_then(mac_bytes);
                        Some(Bss { channel: c.channelNumber() as u32, band: band(&c), signal: pct(n.rssiValue() as i64), bssid, ssid: text(n.ssid()) })
                    })
                    .collect()
            })
            .unwrap_or_default(),
        );
        let ch = i.wlanChannel();
        Some(Wifi {
            signal: pct(i.rssiValue() as i64),
            channel: ch.as_ref().map(|c| c.channelNumber() as u32),
            band: ch.as_deref().and_then(band),
            nearby,
            bssid: text(i.bssid()).as_deref().and_then(mac_bytes),
            ssid: text(i.ssid()),
        })
    }
}

/// The default Wi-Fi interface's name and link for the watch (`watch::Link`): associated, RSSI, noise, transmit rate
/// and channel need no Location; the BSSID comes back nil without it. None: no Wi-Fi interface.
pub fn link() -> Option<(String, crate::watch::Link)> {
    let i = iface(None)?;
    unsafe {
        let name = i.interfaceName()?.to_string();
        if i.interfaceMode() != CWInterfaceMode::Station {
            return Some((name, crate::watch::Link::default()));
        }
        let text = |s: Option<Retained<NSString>>| s.map(|s| s.to_string());
        // CoreWLAN answers 0 now and then between readings: no reading, not a perfect signal.
        let rssi = Some(i.rssiValue() as i32).filter(|r| *r != 0);
        let link = crate::watch::Link {
            associated: true,
            signal: rssi.map(|r| pct(r as i64)),
            rssi,
            noise: Some(i.noiseMeasurement() as i32).filter(|n| *n != 0),
            tx_mbps: Some(i.transmitRate()),
            channel: i.wlanChannel().map(|c| c.channelNumber() as u32),
            bssid: text(i.bssid()).as_deref().and_then(mac_bytes),
        };
        Some((name, link))
    }
}

/// Also the undo of `radio_on` (Undo::Radio). Needs root.
pub fn set_power(name: &str, on: bool) -> Result<(), String> {
    let i = iface(Some(name)).ok_or("Wi-Fi interface not found")?;
    unsafe { i.setPower_error(on) }.map_err(|e| format!("CoreWLAN error {}", e.code()))
}

/// Networks found by a directed scan for `ssid` (count only: names may be hidden). Active scan: fixes and
/// a disconnected Wi-Fi only.
pub fn in_range(name: &str, ssid: &str) -> Result<usize, String> {
    let i = iface(Some(name)).ok_or("Wi-Fi interface not found")?;
    unsafe { i.scanForNetworksWithName_error(Some(&NSString::from_str(ssid))) }.map(|s| s.count()).map_err(|e| format!("CoreWLAN error {}", e.code()))
}

/// Join `ssid` with `password` (password stays out of process arguments). Err carries the CoreWLAN error code.
pub fn associate(name: &str, ssid: &str, password: &str) -> Result<(), i64> {
    let i = iface(Some(name)).ok_or(-3931i64)?;
    unsafe {
        let nets = i.scanForNetworksWithName_error(Some(&NSString::from_str(ssid))).map_err(|e| e.code() as i64)?;
        let net = nets.anyObject().ok_or(-3909i64)?;
        i.associateToNetwork_password_error(&net, Some(&NSString::from_str(password))).map_err(|e| e.code() as i64)
    }
}

/// CoreWLAN errors that mean "wrong password" (kCWInvalidPMKErr, kCWChallengeFailureErr, kCWEAPOLErr,
/// kCWAuthenticationAlgorithmUnsupportedErr, kCWSupplicantTimeoutErr).
pub fn is_auth_failure(code: i64) -> bool {
    matches!(code, -3924 | -3912 | 1 | -3910 | -3925)
}

/// Preferred (remembered) networks, most preferred first. `networksetup` prints one name per tab-indented line.
pub fn preferred(name: &str) -> Vec<String> {
    super::run("networksetup", &["-listpreferredwirelessnetworks", name]).map(|o| parse_preferred(&o)).unwrap_or_default()
}

pub fn parse_preferred(out: &str) -> Vec<String> {
    out.lines().filter_map(|l| l.strip_prefix('\t')).map(|s| s.trim_end().to_string()).filter(|s| !s.is_empty()).collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn preferred_list() {
        let out = "Preferred networks on en0:\n\tHome\n\tCafe Wi-Fi \n\n";
        assert_eq!(super::parse_preferred(out), ["Home", "Cafe Wi-Fi"]);
        assert!(super::parse_preferred("en9 is not a Wi-Fi interface.\n").is_empty());
    }
}
