//! What the OS knows about the local connection: default interface, gateway,
//! resolvers, Wi-Fi signal, interface byte counters and metered status.

use std::net::{IpAddr, Ipv4Addr};

#[derive(Debug, Clone, Default, PartialEq, serde::Serialize)]
pub struct LinkInfo {
    /// A default route exists through some interface.
    pub has_default: bool,
    pub iface_name: String,
    pub wireless: bool,
    pub gateway: Option<Ipv4Addr>,
    pub gateway_mac: Option<String>,
    pub dns_servers: Vec<IpAddr>,
}

pub fn link_info() -> LinkInfo {
    let Ok(iface) = netdev::get_default_interface() else {
        return LinkInfo::default();
    };
    let gw = iface.gateway.as_ref();
    let gateway = gw.and_then(|g| g.ipv4.first().copied());
    let gateway_mac = gw.map(|g| g.mac_addr.to_string()).filter(|m| m != "00:00:00:00:00:00");
    LinkInfo {
        has_default: gateway.is_some(),
        iface_name: iface.friendly_name.clone().unwrap_or_else(|| iface.name.clone()),
        wireless: matches!(iface.if_type, netdev::interface::types::InterfaceType::Wireless80211),
        gateway,
        gateway_mac,
        dns_servers: iface.dns_servers.clone(),
    }
}

#[derive(Debug, Clone, Default, PartialEq, serde::Serialize)]
pub struct WifiInfo {
    pub connected: bool,
    pub ssid: Option<String>,
    pub rssi_dbm: Option<i32>,
    pub link_mbps: Option<u32>,
}

/// Wi-Fi details for the wireless interface. Returns None when the OS will not say
/// (e.g. location permission refused); the caller then relies on the link alone.
pub fn wifi_info() -> Option<WifiInfo> {
    sys::wifi_info()
}

/// True if the OS marks the current connection as metered (or a phone hotspot).
pub fn is_metered() -> bool {
    sys::is_metered()
}

/// Total bytes received / sent across physical interfaces since boot.
pub struct Counters {
    nets: sysinfo::Networks,
}

impl Default for Counters {
    fn default() -> Self {
        Self::new()
    }
}

impl Counters {
    pub fn new() -> Self {
        Counters { nets: sysinfo::Networks::new_with_refreshed_list() }
    }

    /// Bytes received / sent since the last call.
    pub fn delta(&mut self) -> (u64, u64) {
        self.nets.refresh(true);
        let mut rx = 0;
        let mut tx = 0;
        for (name, data) in self.nets.iter() {
            if is_virtual(name) {
                continue;
            }
            rx += data.received();
            tx += data.transmitted();
        }
        (rx, tx)
    }
}

fn is_virtual(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    const EXACT: &[&str] = &["lo", "lo0"];
    const PREFIX: &[&str] = &["veth", "br-", "docker", "utun", "awdl", "llw", "virbr", "vmnet", "vboxnet", "tailscale", "zt", "wg", "gif", "stf", "anpi", "bridge"];
    const CONTAINS: &[&str] = &["loopback", "vethernet", "virtualbox", "vmware", "hyper-v", "wsl", "isatap", "teredo", "pseudo", "wfp", "npcap", "qos packet", "filter", "miniport", "kernel debug"];
    EXACT.contains(&n.as_str()) || PREFIX.iter().any(|p| n.starts_with(p)) || CONTAINS.iter().any(|c| n.contains(c))
}

// ---------------------------------------------------------------------------

#[cfg(windows)]
mod sys {
    use super::WifiInfo;
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::NetworkManagement::WiFi::*;

    pub fn wifi_info() -> Option<WifiInfo> {
        unsafe {
            let mut ver = 0u32;
            let mut h = std::ptr::null_mut();
            if WlanOpenHandle(2, std::ptr::null(), &mut ver, &mut h) != ERROR_SUCCESS {
                return None;
            }
            let mut list: *mut WLAN_INTERFACE_INFO_LIST = std::ptr::null_mut();
            let mut out = None;
            if WlanEnumInterfaces(h, std::ptr::null(), &mut list) == ERROR_SUCCESS && !list.is_null() {
                let n = (*list).dwNumberOfItems as usize;
                let items = std::slice::from_raw_parts((*list).InterfaceInfo.as_ptr(), n);
                // Prefer a connected interface.
                let pick = items.iter().find(|i| i.isState == wlan_interface_state_connected).or(items.first());
                if let Some(info) = pick {
                    let connected = info.isState == wlan_interface_state_connected;
                    let mut w = WifiInfo { connected, ..Default::default() };
                    if connected {
                        let mut size = 0u32;
                        let mut data: *mut core::ffi::c_void = std::ptr::null_mut();
                        if WlanQueryInterface(h, &info.InterfaceGuid, wlan_intf_opcode_current_connection, std::ptr::null(), &mut size, &mut data, std::ptr::null_mut()) == ERROR_SUCCESS && !data.is_null() {
                            let attrs = &*(data as *const WLAN_CONNECTION_ATTRIBUTES);
                            let a = &attrs.wlanAssociationAttributes;
                            let len = (a.dot11Ssid.uSSIDLength as usize).min(32);
                            let ssid = String::from_utf8_lossy(&a.dot11Ssid.ucSSID[..len]).to_string();
                            if !ssid.is_empty() {
                                w.ssid = Some(ssid);
                            }
                            w.link_mbps = Some(a.ulRxRate / 1000);
                            // Signal quality 0-100 maps linearly to -100..-50 dBm (documented by Microsoft).
                            w.rssi_dbm = Some(a.wlanSignalQuality as i32 / 2 - 100);
                            WlanFreeMemory(data);
                        }
                        let mut size = 0u32;
                        let mut data: *mut core::ffi::c_void = std::ptr::null_mut();
                        if WlanQueryInterface(h, &info.InterfaceGuid, wlan_intf_opcode_rssi, std::ptr::null(), &mut size, &mut data, std::ptr::null_mut()) == ERROR_SUCCESS && !data.is_null() {
                            let rssi = *(data as *const i32);
                            if (-120..0).contains(&rssi) {
                                w.rssi_dbm = Some(rssi);
                            }
                            WlanFreeMemory(data);
                        }
                    }
                    out = Some(w);
                }
                WlanFreeMemory(list as *mut _);
            }
            WlanCloseHandle(h, std::ptr::null());
            out
        }
    }

    pub fn is_metered() -> bool {
        use windows::Networking::Connectivity::{NetworkCostType, NetworkInformation};
        let Ok(profile) = NetworkInformation::GetInternetConnectionProfile() else { return false };
        let Ok(cost) = profile.GetConnectionCost() else { return false };
        let ty = cost.NetworkCostType().unwrap_or(NetworkCostType::Unrestricted);
        ty == NetworkCostType::Fixed || ty == NetworkCostType::Variable || cost.Roaming().unwrap_or(false) || cost.OverDataLimit().unwrap_or(false)
    }
}

#[cfg(target_os = "linux")]
mod sys {
    use super::WifiInfo;

    pub fn wifi_info() -> Option<WifiInfo> {
        // /proc/net/wireless: "wlp2s0: 0000   54.  -56.  -256  ..."
        let text = std::fs::read_to_string("/proc/net/wireless").ok()?;
        let line = text.lines().skip(2).next()?;
        let mut parts = line.split_whitespace();
        let _iface = parts.next()?;
        let _status = parts.next()?;
        let _quality = parts.next()?;
        let level: f64 = parts.next()?.trim_end_matches('.').parse().ok()?;
        let ssid = std::process::Command::new("nmcli")
            .args(["-t", "-f", "active,ssid", "dev", "wifi"])
            .output()
            .ok()
            .and_then(|o| String::from_utf8_lossy(&o.stdout).lines().find_map(|l| l.strip_prefix("yes:").map(|s| s.to_string())));
        Some(WifiInfo { connected: true, ssid, rssi_dbm: Some(level as i32), link_mbps: None })
    }

    pub fn is_metered() -> bool {
        std::process::Command::new("nmcli")
            .args(["-t", "-f", "GENERAL.METERED", "dev", "show"])
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).lines().any(|l| l.contains(":yes")))
            .unwrap_or(false)
    }
}

#[cfg(target_os = "macos")]
mod sys {
    use super::WifiInfo;

    // TODO(v0.2): use CoreWLAN directly. system_profiler is slow (~1 s), so the
    // monitor only calls this every 30 s. SSID needs Location Services permission.
    pub fn wifi_info() -> Option<WifiInfo> {
        let out = std::process::Command::new("system_profiler").args(["SPAirPortDataType", "-json"]).output().ok()?;
        let v: serde_json::Value = serde_json::from_slice(&out.stdout).ok()?;
        let ifaces = v["SPAirPortDataType"][0]["spairport_airport_interfaces"].as_array()?;
        for i in ifaces {
            if let Some(cur) = i.get("spairport_current_network_information") {
                let ssid = cur["_name"].as_str().map(|s| s.to_string()).filter(|s| !s.contains("redacted"));
                let rssi = cur["spairport_signal_noise"].as_str().and_then(|s| s.split_whitespace().next()?.parse().ok());
                let rate = cur["spairport_network_rate"].as_u64().map(|r| r as u32);
                return Some(WifiInfo { connected: true, ssid, rssi_dbm: rssi, link_mbps: rate });
            }
        }
        Some(WifiInfo::default())
    }

    pub fn is_metered() -> bool {
        // iPhone personal hotspots hand out 172.20.10.x addresses.
        super::link_info().gateway.is_some_and(|g| g.octets()[..3] == [172, 20, 10])
    }
}

#[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
mod sys {
    pub fn wifi_info() -> Option<super::WifiInfo> {
        None
    }
    pub fn is_metered() -> bool {
        false
    }
}
