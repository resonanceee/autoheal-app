//! Thin safe wrapper over the Native WiFi API (wlanapi.dll). Errors are raw
//! Win32 codes; 5 (ERROR_ACCESS_DENIED) on scan/list/current-connection means
//! the Win11 24H2+ location gate is closed.

use windows::Win32::Foundation::HANDLE;
use windows::Win32::NetworkManagement::WiFi::*;
use windows::core::{GUID, PCWSTR, PWSTR};

pub const ACCESS_DENIED: u32 = 5;

pub struct Wlan(HANDLE);

pub struct Iface {
    pub guid: GUID,
    pub connected: bool,
}

#[derive(Clone, Debug)]
pub struct Net {
    pub ssid: String,
    pub profile: String,
    pub signal: u32,
    pub secured: bool,
    pub auth: i32,
    pub cipher: i32,
    pub connected: bool,
}

fn check(code: u32) -> Result<(), u32> {
    if code == 0 { Ok(()) } else { Err(code) }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn from_wide(buf: &[u16]) -> String {
    let n = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..n])
}

pub fn guid_str(g: &GUID) -> String {
    format!("{g:?}")
}

pub fn parse_guid(s: &str) -> Option<GUID> {
    GUID::try_from(s.trim_matches(|c| c == '{' || c == '}')).ok()
}

impl Drop for Wlan {
    fn drop(&mut self) {
        unsafe { WlanCloseHandle(self.0, None) };
    }
}

impl Wlan {
    pub fn open() -> Result<Self, u32> {
        let (mut ver, mut h) = (0u32, HANDLE::default());
        check(unsafe { WlanOpenHandle(2, None, &mut ver, &mut h) })?;
        Ok(Wlan(h))
    }

    pub fn interfaces(&self) -> Result<Vec<Iface>, u32> {
        let mut list: *mut WLAN_INTERFACE_INFO_LIST = std::ptr::null_mut();
        check(unsafe { WlanEnumInterfaces(self.0, None, &mut list) })?;
        let out = unsafe {
            let items = std::slice::from_raw_parts((*list).InterfaceInfo.as_ptr(), (*list).dwNumberOfItems as usize);
            let v = items.iter().map(|i| Iface { guid: i.InterfaceGuid, connected: i.isState == wlan_interface_state_connected }).collect();
            WlanFreeMemory(list as _);
            v
        };
        Ok(out)
    }

    /// (software_on, hardware_on) per PHY.
    pub fn radio(&self, g: &GUID) -> Result<Vec<(bool, bool)>, u32> {
        let (mut size, mut data) = (0u32, std::ptr::null_mut());
        check(unsafe { WlanQueryInterface(self.0, g, wlan_intf_opcode_radio_state, None, &mut size, &mut data, None) })?;
        let out = unsafe {
            let rs = &*(data as *const WLAN_RADIO_STATE);
            let v = rs.PhyRadioState[..(rs.dwNumberOfPhys as usize).min(64)]
                .iter()
                .map(|p| (p.dot11SoftwareRadioState == dot11_radio_state_on, p.dot11HardwareRadioState == dot11_radio_state_on))
                .collect();
            WlanFreeMemory(data);
            v
        };
        Ok(out)
    }

    pub fn set_radio(&self, g: &GUID, on: bool) -> Result<(), u32> {
        let phys = self.radio(g)?.len().max(1);
        for i in 0..phys {
            let st = WLAN_PHY_RADIO_STATE {
                dwPhyIndex: i as u32,
                dot11SoftwareRadioState: if on { dot11_radio_state_on } else { dot11_radio_state_off },
                dot11HardwareRadioState: dot11_radio_state_on, // ignored on set
            };
            let p = &st as *const _ as *const core::ffi::c_void;
            check(unsafe { WlanSetInterface(self.0, g, wlan_intf_opcode_radio_state, size_of_val(&st) as u32, p, None) })?;
        }
        Ok(())
    }

    pub fn scan(&self, g: &GUID) -> Result<(), u32> {
        check(unsafe { WlanScan(self.0, g, None, None, None) })
    }

    /// One entry per SSID+profile; Windows lists an SSID twice when it has a profile.
    pub fn networks(&self, g: &GUID) -> Result<Vec<Net>, u32> {
        let mut list: *mut WLAN_AVAILABLE_NETWORK_LIST = std::ptr::null_mut();
        check(unsafe { WlanGetAvailableNetworkList(self.0, g, 0, None, &mut list) })?;
        let out = unsafe {
            let items = std::slice::from_raw_parts((*list).Network.as_ptr(), (*list).dwNumberOfItems as usize);
            let v = items
                .iter()
                .map(|n| Net {
                    ssid: String::from_utf8_lossy(&n.dot11Ssid.ucSSID[..(n.dot11Ssid.uSSIDLength as usize).min(32)]).into_owned(),
                    profile: from_wide(&n.strProfileName),
                    signal: n.wlanSignalQuality,
                    secured: n.bSecurityEnabled.as_bool(),
                    auth: n.dot11DefaultAuthAlgorithm.0,
                    cipher: n.dot11DefaultCipherAlgorithm.0,
                    connected: n.dwFlags & WLAN_AVAILABLE_NETWORK_CONNECTED != 0,
                })
                .collect();
            WlanFreeMemory(list as _);
            v
        };
        Ok(out)
    }

    /// Every radio of the last scan (cached, no new one), as `router::ScanRow`s. Location-gated like `networks`.
    pub fn bss_list(&self, g: &GUID) -> Result<Vec<crate::router::ScanRow>, u32> {
        let mut list: *mut WLAN_BSS_LIST = std::ptr::null_mut();
        // No SSID: every BSS (the type and security arguments are then ignored).
        check(unsafe { WlanGetNetworkBssList(self.0, g, None, dot11_BSS_type_any, false, None, &mut list) })?;
        let out = unsafe {
            let items = std::slice::from_raw_parts((*list).wlanBssEntries.as_ptr(), (*list).dwNumberOfItems as usize);
            let v = items
                .iter()
                .map(|b| {
                    let ssid = String::from_utf8_lossy(&b.dot11Ssid.ucSSID[..(b.dot11Ssid.uSSIDLength as usize).min(32)]).into_owned();
                    (ssid, b.dot11Bssid, b.uLinkQuality, b.ulChCenterFrequency)
                })
                .collect();
            WlanFreeMemory(list as _);
            v
        };
        Ok(out)
    }

    /// The BSSID this interface is connected to. Location-gated like `networks`.
    pub fn current_bssid(&self, g: &GUID) -> Result<[u8; 6], u32> {
        let (mut size, mut data) = (0u32, std::ptr::null_mut());
        check(unsafe { WlanQueryInterface(self.0, g, wlan_intf_opcode_current_connection, None, &mut size, &mut data, None) })?;
        let out = unsafe {
            let b = (*(data as *const WLAN_CONNECTION_ATTRIBUTES)).wlanAssociationAttributes.dot11Bssid;
            WlanFreeMemory(data);
            b
        };
        Ok(out)
    }

    /// The current connection's BSSID, link quality (0-100 %) and transmit rate (kbps). Location-gated like
    /// `current_bssid`.
    pub fn connection(&self, g: &GUID) -> Result<([u8; 6], u32, u32), u32> {
        let (mut size, mut data) = (0u32, std::ptr::null_mut());
        check(unsafe { WlanQueryInterface(self.0, g, wlan_intf_opcode_current_connection, None, &mut size, &mut data, None) })?;
        let out = unsafe {
            let a = &(*(data as *const WLAN_CONNECTION_ATTRIBUTES)).wlanAssociationAttributes;
            let v = (a.dot11Bssid, a.wlanSignalQuality, a.ulTxRate);
            WlanFreeMemory(data);
            v
        };
        Ok(out)
    }

    pub fn profiles(&self, g: &GUID) -> Result<Vec<String>, u32> {
        let mut list: *mut WLAN_PROFILE_INFO_LIST = std::ptr::null_mut();
        check(unsafe { WlanGetProfileList(self.0, g, None, &mut list) })?;
        let out = unsafe {
            let items = std::slice::from_raw_parts((*list).ProfileInfo.as_ptr(), (*list).dwNumberOfItems as usize);
            let v = items.iter().map(|p| from_wide(&p.strProfileName)).collect();
            WlanFreeMemory(list as _);
            v
        };
        Ok(out)
    }

    /// Profile XML with the key left encrypted (never plaintext).
    pub fn profile_xml(&self, g: &GUID, name: &str) -> Result<String, u32> {
        let w = wide(name);
        let mut xml = PWSTR::null();
        check(unsafe { WlanGetProfile(self.0, g, PCWSTR(w.as_ptr()), None, &mut xml, None, None) })?;
        let s = unsafe { xml.to_string().unwrap_or_default() };
        unsafe { WlanFreeMemory(xml.0 as _) };
        Ok(s)
    }

    /// Err((win32 code, WLAN_REASON_CODE)).
    pub fn set_profile(&self, g: &GUID, xml: &str) -> Result<(), (u32, u32)> {
        let w = wide(xml);
        let mut reason = 0u32;
        let rc = unsafe { WlanSetProfile(self.0, g, 0, PCWSTR(w.as_ptr()), PCWSTR::null(), true, None, &mut reason) };
        if rc == 0 { Ok(()) } else { Err((rc, reason)) }
    }

    pub fn delete_profile(&self, g: &GUID, name: &str) -> Result<(), u32> {
        let w = wide(name);
        check(unsafe { WlanDeleteProfile(self.0, g, PCWSTR(w.as_ptr()), None) })
    }

    pub fn connect(&self, g: &GUID, profile: &str) -> Result<(), u32> {
        let w = wide(profile);
        let params = WLAN_CONNECTION_PARAMETERS {
            wlanConnectionMode: wlan_connection_mode_profile,
            strProfile: PCWSTR(w.as_ptr()),
            pDot11Ssid: std::ptr::null_mut(),
            pDesiredBssidList: std::ptr::null_mut(),
            dot11BssType: dot11_BSS_type_any,
            dwFlags: 0,
        };
        check(unsafe { WlanConnect(self.0, g, &params, None) })
    }

    pub fn is_connected(&self, g: &GUID) -> bool {
        self.interfaces().map(|v| v.iter().any(|i| i.guid == *g && i.connected)).unwrap_or(false)
    }
}

/// The Wi-Fi link for the watch (`watch::Link`): associated from the interface state (never gated), quality, BSSID and
/// rate when Location consent lets the current connection be read. None: no Wi-Fi interface.
pub fn link() -> Option<crate::watch::Link> {
    let w = Wlan::open().ok()?;
    let i = w.interfaces().ok()?.into_iter().next()?;
    let mut l = crate::watch::Link { associated: i.connected, ..Default::default() };
    if let Some((bssid, quality, tx)) = i.connected.then(|| w.connection(&i.guid).ok()).flatten() {
        (l.bssid, l.signal, l.tx_mbps) = (Some(bssid), Some(quality.min(100) as u8), Some(f64::from(tx) / 1000.0));
    }
    Some(l)
}

/// WLAN_REASON_CODE in the MSM security range = authentication/key failure.
pub fn is_auth_failure(reason: u32) -> bool {
    (WLAN_REASON_CODE_MSMSEC_BASE..=WLAN_REASON_CODE_MSMSEC_END).contains(&reason)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Read-only, on a real machine (the lab laptop): every WiFi fact the router check reads, as error codes and
    /// counts (no names, no BSSIDs). With the radio off or Location consent missing each call fails with its code
    /// (ERROR_NDIS_DOT11_POWER_STATE_INVALID, 5) and `router::wifi_of_scan` is never reached: no WiFi facts, no panic.
    /// `cargo test -p autoheal-core wlan::tests::live -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn live() {
        let w = Wlan::open().expect("WlanOpenHandle");
        for i in w.interfaces().expect("WlanEnumInterfaces") {
            let g = i.guid;
            println!("interface connected={} radio={:?}", i.connected, w.radio(&g));
            let nets = w.networks(&g);
            println!("networks: {:?}", nets.as_ref().map(|n| n.len()));
            let rows = w.bss_list(&g);
            println!("bss_list: {:?}", rows.as_ref().map(|r| r.iter().map(|(_, _, q, khz)| (*q, khz / 1000)).collect::<Vec<_>>()));
            println!("current_bssid: {:?}", w.current_bssid(&g).map(|_| "some"));
            // What router_probe builds from them (None when the signal can't be read).
            let wifi = nets.ok().and_then(|n| n.into_iter().find(|n| n.connected)).map(|n| crate::router::wifi_of_scan(n.signal.min(100) as u8, w.current_bssid(&g).ok(), &rows.unwrap_or_default()));
            println!("wifi: {}", serde_json::to_string(&wifi).unwrap());
        }
    }
}
