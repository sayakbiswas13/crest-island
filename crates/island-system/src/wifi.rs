//! Wi-Fi: the connected network's name, and the list of networks in range.
//!
//! The name comes from the internet connection profile, which needs no
//! consent. The list comes from the Native Wifi API and is only read when
//! asked for (the list is open): on Windows 11 24H2 and later
//! `WlanScan` and `WlanGetAvailableNetworkList` need the user's location
//! consent, Windows asks for it once on first use, and they return
//! `ERROR_ACCESS_DENIED` without it.
//! <https://learn.microsoft.com/windows/win32/nativewifi/wi-fi-access-location-changes>
//! <https://learn.microsoft.com/windows/win32/api/wlanapi/nf-wlanapi-wlangetavailablenetworklist>

use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use windows::core::{GUID, PCWSTR};
use windows::Networking::Connectivity::{NetworkInformation, NetworkStatusChangedEventHandler};
use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_SUCCESS, HANDLE};
use windows::Win32::NetworkManagement::WiFi::{
    dot11_BSS_type_infrastructure, wlan_connection_mode_profile,
    wlan_notification_acm_connection_complete, wlan_notification_acm_disconnected,
    wlan_notification_acm_scan_complete, wlan_notification_acm_scan_fail, WlanCloseHandle,
    WlanConnect, WlanDisconnect, WlanEnumInterfaces, WlanFreeMemory, WlanGetAvailableNetworkList,
    WlanOpenHandle, WlanRegisterNotification, WlanScan, L2_NOTIFICATION_DATA,
    WLAN_AVAILABLE_NETWORK, WLAN_AVAILABLE_NETWORK_CONNECTED, WLAN_AVAILABLE_NETWORK_HAS_PROFILE,
    WLAN_CONNECTION_PARAMETERS, WLAN_NOTIFICATION_SOURCE_ACM,
};

use crate::wait::init_com;
use crate::{Event, Out};

/// One network in range.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Network {
    pub name: String,
    /// Signal quality, 0..=100.
    pub signal: u8,
    pub secured: bool,
    pub connected: bool,
    /// Windows has a saved profile for it, so it can be joined without
    /// asking for a password. The profile's name, kept for connecting.
    pub profile: Option<String>,
}

/// The networks in range, or why they cannot be listed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Networks {
    List(Vec<Network>),
    /// Windows refused: location access is off for this app.
    NeedsLocation,
    /// No Wi-Fi adapter, the radio is off, or the service did not answer.
    Unavailable,
}

pub(crate) enum Cmd {
    /// Scan and report the list.
    Scan,
    /// Join a network through its saved profile.
    Connect(String),
    /// Leave the network this PC is on.
    Disconnect,
    /// The connection changed (from a Windows notification).
    Changed,
    /// A scan finished (from a Windows notification).
    Scanned,
}

/// Where Windows' notification callback sends. There is one Wi-Fi thread.
static NOTIFY: Mutex<Option<Sender<Cmd>>> = Mutex::new(None);

/// Runs on a Windows thread: must only queue and return.
unsafe extern "system" fn on_notify(data: *mut L2_NOTIFICATION_DATA, _: *mut core::ffi::c_void) {
    // SAFETY: Windows passes a valid pointer for the duration of the call.
    let Some(data) = (unsafe { data.as_ref() }) else {
        return;
    };
    let code = data.NotificationCode as i32;
    let cmd = if code == wlan_notification_acm_scan_complete.0
        || code == wlan_notification_acm_scan_fail.0
    {
        Cmd::Scanned
    } else if code == wlan_notification_acm_connection_complete.0
        || code == wlan_notification_acm_disconnected.0
    {
        Cmd::Changed
    } else {
        return;
    };
    if let Ok(guard) = NOTIFY.lock() {
        if let Some(tx) = guard.as_ref() {
            let _ = tx.send(cmd);
        }
    }
}

/// Name of the Wi-Fi network this PC is connected to, if any.
fn connected_name() -> Option<String> {
    let profile = NetworkInformation::GetInternetConnectionProfile().ok()?;
    if !profile.IsWlanConnectionProfile().ok()? {
        return None;
    }
    let name = profile
        .WlanConnectionProfileDetails()
        .ok()?
        .GetConnectedSsid()
        .ok()?
        .to_string_lossy();
    (!name.is_empty()).then_some(name)
}

struct Wlan {
    handle: HANDLE,
    interface: GUID,
}

impl Wlan {
    fn open() -> Option<Self> {
        let (mut version, mut handle) = (0u32, HANDLE::default());
        // SAFETY: out pointers are valid locals. Client version 2 = Vista+.
        if unsafe { WlanOpenHandle(2, None, &mut version, &mut handle) } != ERROR_SUCCESS.0 {
            return None;
        }
        let mut list = std::ptr::null_mut();
        // SAFETY: handle is open; the list is freed before leaving the block.
        let found = unsafe {
            if WlanEnumInterfaces(handle, None, &mut list) != ERROR_SUCCESS.0 || list.is_null() {
                None
            } else {
                let first =
                    ((*list).dwNumberOfItems > 0).then(|| (*list).InterfaceInfo[0].InterfaceGuid);
                WlanFreeMemory(list.cast());
                first
            }
        };
        let Some(interface) = found else {
            // SAFETY: closing the handle opened above.
            unsafe { WlanCloseHandle(handle, None) };
            return None;
        };
        // SAFETY: the callback is a plain function that lives forever.
        unsafe {
            WlanRegisterNotification(
                handle,
                WLAN_NOTIFICATION_SOURCE_ACM,
                true,
                Some(on_notify),
                None,
                None,
                None,
            );
        }
        Some(Self { handle, interface })
    }

    /// Ask the driver to scan. Returns at once.
    fn scan(&self) -> u32 {
        // SAFETY: open handle and a valid interface id.
        unsafe { WlanScan(self.handle, &self.interface, None, None, None) }
    }

    fn list(&self) -> Networks {
        let mut list = std::ptr::null_mut();
        // SAFETY: open handle; the list is freed below.
        let code = unsafe {
            WlanGetAvailableNetworkList(self.handle, &self.interface, 0, None, &mut list)
        };
        if code == ERROR_ACCESS_DENIED.0 {
            return Networks::NeedsLocation;
        }
        if code != ERROR_SUCCESS.0 || list.is_null() {
            return Networks::Unavailable;
        }
        // SAFETY: Windows returned `dwNumberOfItems` entries starting at
        // `Network`; they are copied out before the memory is freed.
        let raw: Vec<WLAN_AVAILABLE_NETWORK> = unsafe {
            let count = (*list).dwNumberOfItems as usize;
            let first = std::ptr::addr_of!((*list).Network).cast::<WLAN_AVAILABLE_NETWORK>();
            let copy = std::slice::from_raw_parts(first, count).to_vec();
            WlanFreeMemory(list.cast());
            copy
        };
        Networks::List(tidy(raw.iter().filter_map(network).collect()))
    }

    /// Leave the current network. The page warns that the network's profile
    /// may become on-demand (no automatic reconnect) afterwards, as when
    /// disconnecting from Windows' own list.
    /// <https://learn.microsoft.com/windows/win32/api/wlanapi/nf-wlanapi-wlandisconnect>
    fn disconnect(&self) -> bool {
        // SAFETY: the handle and interface id are this object's own.
        unsafe { WlanDisconnect(self.handle, &self.interface, None) == ERROR_SUCCESS.0 }
    }

    fn connect(&self, profile: &str) -> bool {
        let name: Vec<u16> = profile.encode_utf16().chain(Some(0)).collect();
        let params = WLAN_CONNECTION_PARAMETERS {
            wlanConnectionMode: wlan_connection_mode_profile,
            strProfile: PCWSTR(name.as_ptr()),
            pDot11Ssid: std::ptr::null_mut(),
            pDesiredBssidList: std::ptr::null_mut(),
            dot11BssType: dot11_BSS_type_infrastructure,
            dwFlags: 0,
        };
        // SAFETY: `name` outlives the call, which returns immediately.
        unsafe { WlanConnect(self.handle, &self.interface, &params, None) == ERROR_SUCCESS.0 }
    }
}

fn network(n: &WLAN_AVAILABLE_NETWORK) -> Option<Network> {
    let len = (n.dot11Ssid.uSSIDLength as usize).min(32);
    let name = String::from_utf8_lossy(&n.dot11Ssid.ucSSID[..len]).into_owned();
    if name.is_empty() {
        // Hidden network: nothing to show.
        return None;
    }
    let end = n.strProfileName.iter().position(|c| *c == 0).unwrap_or(0);
    let profile = String::from_utf16_lossy(&n.strProfileName[..end]);
    Some(Network {
        name,
        signal: n.wlanSignalQuality.min(100) as u8,
        secured: n.bSecurityEnabled.as_bool(),
        connected: n.dwFlags & WLAN_AVAILABLE_NETWORK_CONNECTED != 0,
        profile: (n.dwFlags & WLAN_AVAILABLE_NETWORK_HAS_PROFILE != 0 && !profile.is_empty())
            .then_some(profile),
    })
}

/// One row per name (Windows lists a network once per profile and once
/// without), connected first, then known networks, then by signal.
pub(crate) fn tidy(mut all: Vec<Network>) -> Vec<Network> {
    all.sort_by_key(|n| (!n.connected, n.profile.is_none(), 100 - n.signal));
    let mut out: Vec<Network> = Vec::new();
    for n in all {
        if !out.iter().any(|o| o.name == n.name) {
            out.push(n);
        }
    }
    out
}

pub(crate) fn start(out: Out) -> Sender<Cmd> {
    let (tx, rx) = channel();
    let own = tx.clone();
    std::thread::spawn(move || {
        init_com();
        if let Ok(mut slot) = NOTIFY.lock() {
            *slot = Some(own.clone());
        }
        let changed = own.clone();
        // Keeps the name current when the connection changes by any route.
        let _ = NetworkInformation::NetworkStatusChanged(&NetworkStatusChangedEventHandler::new(
            move |_| {
                let _ = changed.send(Cmd::Changed);
                Ok(())
            },
        ));
        let mut name = connected_name();
        out.send(Event::WifiName(name.clone()));
        let mut wlan: Option<Wlan> = None;
        // A scan was requested and its result is still to be reported.
        let mut scanning: Option<Instant> = None;
        loop {
            // "wait to receive the scan_complete notification or timeout
            // after 4 seconds" (WlanScan documentation).
            let cmd = match scanning {
                Some(since) => {
                    let left = Duration::from_secs(4).saturating_sub(since.elapsed());
                    match rx.recv_timeout(left) {
                        Ok(cmd) => cmd,
                        Err(RecvTimeoutError::Timeout) => Cmd::Scanned,
                        Err(RecvTimeoutError::Disconnected) => return,
                    }
                }
                None => match rx.recv() {
                    Ok(cmd) => cmd,
                    Err(_) => return,
                },
            };
            match cmd {
                Cmd::Scan => {
                    if wlan.is_none() {
                        wlan = Wlan::open();
                    }
                    let Some(w) = &wlan else {
                        out.send(Event::Networks(Networks::Unavailable));
                        continue;
                    };
                    // What Windows already knows, at once; then the fresh scan.
                    let known = w.list();
                    let denied = known == Networks::NeedsLocation;
                    out.send(Event::Networks(known));
                    if !denied && w.scan() == ERROR_SUCCESS.0 {
                        scanning = Some(Instant::now());
                        out.send(Event::WifiScanning(true));
                    }
                }
                Cmd::Scanned => {
                    if scanning.take().is_some() {
                        out.send(Event::WifiScanning(false));
                        if let Some(w) = &wlan {
                            out.send(Event::Networks(w.list()));
                        }
                    }
                }
                Cmd::Connect(profile) => {
                    let ok = wlan.as_ref().is_some_and(|w| w.connect(&profile));
                    if !ok {
                        out.send(Event::WifiFailed("Could not connect"));
                    }
                }
                Cmd::Disconnect => {
                    let ok = wlan.as_ref().is_some_and(Wlan::disconnect);
                    if !ok {
                        out.send(Event::WifiFailed("Could not disconnect"));
                    }
                }
                Cmd::Changed => {
                    let now = connected_name();
                    if now != name {
                        name = now;
                        out.send(Event::WifiName(name.clone()));
                    }
                }
            }
        }
    });
    tx
}

#[cfg(test)]
mod tests {
    use super::*;

    fn net(name: &str, signal: u8, connected: bool, profile: bool) -> Network {
        Network {
            name: name.into(),
            signal,
            secured: true,
            connected,
            profile: profile.then(|| name.to_string()),
        }
    }

    #[test]
    fn tidy_keeps_one_row_per_name_and_orders_them() {
        let rows = tidy(vec![
            net("Cafe", 90, false, false),
            net("Home", 60, true, true),
            net("Home", 60, false, false),
            net("Office", 40, false, true),
            net("Far", 10, false, false),
        ]);
        let names: Vec<&str> = rows.iter().map(|n| n.name.as_str()).collect();
        assert_eq!(names, ["Home", "Office", "Cafe", "Far"]);
        assert!(rows[0].connected && rows[0].profile.is_some());
    }
}
