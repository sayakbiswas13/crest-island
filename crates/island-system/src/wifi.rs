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
    WlanConnect, WlanDeleteProfile, WlanDisconnect, WlanEnumInterfaces, WlanFreeMemory,
    WlanGetAvailableNetworkList, WlanGetProfileList, WlanOpenHandle, WlanRegisterNotification,
    WlanScan, WlanSetProfile, DOT11_AUTH_ALGO_80211_OPEN, DOT11_AUTH_ALGO_OWE,
    DOT11_AUTH_ALGO_RSNA_PSK, DOT11_AUTH_ALGO_WPA3_SAE, DOT11_AUTH_ALGO_WPA_PSK,
    DOT11_CIPHER_ALGO_NONE, DOT11_CIPHER_ALGO_TKIP, L2_NOTIFICATION_DATA, WLAN_AVAILABLE_NETWORK,
    WLAN_AVAILABLE_NETWORK_CONNECTED, WLAN_AVAILABLE_NETWORK_HAS_PROFILE,
    WLAN_CONNECTION_NOTIFICATION_DATA, WLAN_CONNECTION_PARAMETERS, WLAN_NOTIFICATION_SOURCE_ACM,
    WLAN_PROFILE_INFO, WLAN_PROFILE_USER, WLAN_REASON_CODE_SUCCESS,
};

use crate::wait::init_com;
use crate::{Event, Out};

/// How a network is protected, as far as joining it goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lock {
    /// No password.
    Open,
    /// Encrypted without a password (opportunistic wireless encryption).
    Owe,
    /// WPA with a password.
    Wpa { tkip: bool },
    /// WPA2 with a password.
    Wpa2 { tkip: bool },
    /// WPA3 with a password.
    Wpa3,
    /// Anything else (a sign-in of its own, WEP): Windows' own list joins it.
    Other,
}

impl Lock {
    /// Joining it for the first time takes a password.
    pub fn asks_key(self) -> bool {
        matches!(self, Lock::Wpa { .. } | Lock::Wpa2 { .. } | Lock::Wpa3)
    }

    /// This app can join it for the first time (with [`Lock::asks_key`]
    /// saying whether a password is wanted).
    pub fn joinable(self) -> bool {
        self != Lock::Other
    }

    /// Whether `key` can be a password for this kind of network: 8 to 63
    /// printable ASCII characters, or for WPA and WPA2 also 64 hexadecimal
    /// digits.
    /// <https://learn.microsoft.com/windows/win32/nativewifi/wlan-profileschema-sharedkey-security-element>
    pub fn key_fits(self, key: &str) -> bool {
        let phrase = (8..=63).contains(&key.len()) && key.bytes().all(|b| (32..=126).contains(&b));
        let hex = key.len() == 64 && key.bytes().all(|b| b.is_ascii_hexdigit());
        match self {
            Lock::Wpa3 => phrase,
            Lock::Wpa { .. } | Lock::Wpa2 { .. } => phrase || hex,
            Lock::Open | Lock::Owe | Lock::Other => false,
        }
    }
}

/// One network in range.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Network {
    pub name: String,
    /// The name as the network sends it (it need not be valid text).
    pub ssid: Vec<u8>,
    pub lock: Lock,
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
    /// Join a network Windows has no profile for: save one, then connect.
    Join {
        name: String,
        ssid: Vec<u8>,
        lock: Lock,
        key: Option<String>,
    },
    /// Windows has finished a connection attempt, with its reason code
    /// (`WLAN_REASON_CODE_SUCCESS` when it worked).
    Done(u32),
    /// Leave the network this PC is on.
    Disconnect,
    /// The connection changed (from a Windows notification).
    Changed,
    /// A scan finished (from a Windows notification).
    Scanned,
    /// The listing thread's answer, and whether it started a fresh scan.
    Listed(Networks, bool),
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
    } else if code == wlan_notification_acm_connection_complete.0 {
        // "If the connection fails, this field indicates the reason for
        // the failure" (WLAN_CONNECTION_NOTIFICATION_DATA).
        let size = std::mem::size_of::<WLAN_CONNECTION_NOTIFICATION_DATA>();
        let reason = if data.pData.is_null() || (data.dwDataSize as usize) < size {
            WLAN_REASON_CODE_SUCCESS
        } else {
            // SAFETY: Windows says the data is this structure for this
            // notification, and it is at least that large.
            unsafe { (*data.pData.cast::<WLAN_CONNECTION_NOTIFICATION_DATA>()).wlanReasonCode }
        };
        Cmd::Done(reason)
    } else if code == wlan_notification_acm_disconnected.0 {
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
    /// `notify`: have Windows report scans and connections to this thread's
    /// channel (one handle only, or everything is reported twice).
    fn open(notify: bool) -> Option<Self> {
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
        if !notify {
            return Some(Self { handle, interface });
        }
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

    /// Names of the networks Windows has a saved profile for. Unlike the
    /// list of networks in range, this is not among the calls Windows ties
    /// to location access.
    /// <https://learn.microsoft.com/windows/win32/nativewifi/wi-fi-access-location-changes>
    fn saved(&self) -> Vec<String> {
        let mut list = std::ptr::null_mut();
        // SAFETY: open handle; the list is freed below.
        let code = unsafe { WlanGetProfileList(self.handle, &self.interface, None, &mut list) };
        if code != ERROR_SUCCESS.0 || list.is_null() {
            return Vec::new();
        }
        // SAFETY: Windows returned `dwNumberOfItems` entries starting at
        // `ProfileInfo`; they are copied out before the memory is freed.
        unsafe {
            let count = (*list).dwNumberOfItems as usize;
            let first = std::ptr::addr_of!((*list).ProfileInfo).cast::<WLAN_PROFILE_INFO>();
            let names = std::slice::from_raw_parts(first, count)
                .iter()
                .map(|p| {
                    let end = p.strProfileName.iter().position(|c| *c == 0).unwrap_or(0);
                    String::from_utf16_lossy(&p.strProfileName[..end])
                })
                .filter(|n| !n.is_empty())
                .collect();
            WlanFreeMemory(list.cast());
            names
        }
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
    fn disconnect(&self) -> u32 {
        // SAFETY: the handle and interface id are this object's own.
        unsafe { WlanDisconnect(self.handle, &self.interface, None) }
    }

    /// Save a profile from its XML, for every user of this PC as Windows'
    /// own list does, or for this user alone if that is refused. The text
    /// may hold a password: it is wiped before returning.
    /// <https://learn.microsoft.com/windows/win32/api/wlanapi/nf-wlanapi-wlansetprofile>
    fn set_profile(&self, xml: String) -> u32 {
        let mut wide: Vec<u16> = xml.encode_utf16().chain(Some(0)).collect();
        wipe(xml);
        let mut code = ERROR_ACCESS_DENIED.0;
        for flags in [0, WLAN_PROFILE_USER] {
            let mut reason = 0u32;
            // SAFETY: `wide` is NUL-terminated and outlives the call.
            code = unsafe {
                WlanSetProfile(
                    self.handle,
                    &self.interface,
                    flags,
                    PCWSTR(wide.as_ptr()),
                    PCWSTR::null(),
                    true,
                    None,
                    &mut reason,
                )
            };
            if code != ERROR_ACCESS_DENIED.0 {
                break;
            }
        }
        wide.fill(0);
        std::hint::black_box(&wide);
        code
    }

    fn delete_profile(&self, profile: &str) -> u32 {
        let name: Vec<u16> = profile.encode_utf16().chain(Some(0)).collect();
        // SAFETY: `name` is NUL-terminated and outlives the call.
        unsafe { WlanDeleteProfile(self.handle, &self.interface, PCWSTR(name.as_ptr()), None) }
    }

    fn connect(&self, profile: &str) -> u32 {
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
        unsafe { WlanConnect(self.handle, &self.interface, &params, None) }
    }
}

/// Overwrite a text that held a password before it is freed.
fn wipe(text: String) {
    let mut bytes = text.into_bytes();
    bytes.fill(0);
    std::hint::black_box(&bytes);
}

fn lock_of(n: &WLAN_AVAILABLE_NETWORK) -> Lock {
    let (auth, cipher) = (n.dot11DefaultAuthAlgorithm, n.dot11DefaultCipherAlgorithm);
    let tkip = cipher == DOT11_CIPHER_ALGO_TKIP;
    if !n.bSecurityEnabled.as_bool()
        || (auth == DOT11_AUTH_ALGO_80211_OPEN && cipher == DOT11_CIPHER_ALGO_NONE)
    {
        Lock::Open
    } else if auth == DOT11_AUTH_ALGO_OWE {
        Lock::Owe
    } else if auth == DOT11_AUTH_ALGO_WPA_PSK {
        Lock::Wpa { tkip }
    } else if auth == DOT11_AUTH_ALGO_RSNA_PSK {
        Lock::Wpa2 { tkip }
    } else if auth == DOT11_AUTH_ALGO_WPA3_SAE {
        Lock::Wpa3
    } else {
        Lock::Other
    }
}

fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c => out.push(c),
        }
    }
    out
}

/// The profile Windows is given for a network joined from here: named
/// after the network; one with a password reconnects by itself later, as
/// one joined from Windows' own list does, an open one does not. `None`
/// when this kind of network cannot be described or the password does not
/// fit it.
/// <https://learn.microsoft.com/windows/win32/nativewifi/wlan-profileschema-authencryption-security-element>
pub(crate) fn profile_xml(
    name: &str,
    ssid: &[u8],
    lock: Lock,
    key: Option<&str>,
) -> Option<String> {
    let (auth, cipher) = match lock {
        Lock::Open => ("open", "none"),
        Lock::Owe => ("OWE", "AES"),
        Lock::Wpa { tkip } => ("WPAPSK", if tkip { "TKIP" } else { "AES" }),
        Lock::Wpa2 { tkip } => ("WPA2PSK", if tkip { "TKIP" } else { "AES" }),
        Lock::Wpa3 => ("WPA3SAE", "AES"),
        Lock::Other => return None,
    };
    if name.is_empty() || ssid.is_empty() || ssid.len() > 32 {
        return None;
    }
    let shared = if lock.asks_key() {
        let key = key.filter(|k| lock.key_fits(k))?;
        let kind = if key.len() == 64 {
            "networkKey"
        } else {
            "passPhrase"
        };
        format!(
            "<sharedKey><keyType>{kind}</keyType><protected>false</protected>\
             <keyMaterial>{}</keyMaterial></sharedKey>",
            escape(key)
        )
    } else {
        String::new()
    };
    let hex: String = ssid.iter().map(|b| format!("{b:02X}")).collect();
    let mode = if lock.asks_key() { "auto" } else { "manual" };
    let name = escape(name);
    Some(format!(
        "<?xml version=\"1.0\"?>\
         <WLANProfile xmlns=\"http://www.microsoft.com/networking/WLAN/profile/v1\">\
         <name>{name}</name>\
         <SSIDConfig><SSID><hex>{hex}</hex><name>{name}</name></SSID></SSIDConfig>\
         <connectionType>ESS</connectionType><connectionMode>{mode}</connectionMode>\
         <MSM><security><authEncryption><authentication>{auth}</authentication>\
         <encryption>{cipher}</encryption><useOneX>false</useOneX></authEncryption>\
         {shared}</security></MSM></WLANProfile>"
    ))
}

/// The rows to show while Windows will not say which networks are in
/// range: the saved networks, the connected one first, then the one this
/// PC was last on (so a network just left can be joined again), then in
/// Windows' own order of preference. Their signal is unknown.
pub(crate) fn saved_rows(
    saved: Vec<String>,
    connected: Option<&str>,
    last: Option<&str>,
) -> Vec<Network> {
    let mut rows: Vec<Network> = saved
        .into_iter()
        .map(|name| Network {
            ssid: name.as_bytes().to_vec(),
            lock: Lock::Other,
            signal: 0,
            secured: false,
            connected: connected == Some(name.as_str()),
            profile: Some(name.clone()),
            name,
        })
        .collect();
    rows.sort_by_key(|n| (!n.connected, last != Some(n.name.as_str())));
    rows
}

/// What the listing thread is asked for.
enum Look {
    /// What Windows knows now, then start a fresh scan.
    Fresh,
    /// The list again (a scan has ended).
    Again,
}

/// Listing networks can wait for as long as Windows' question about
/// location access stays unanswered, so it has a thread of its own: joining
/// and leaving a network never wait behind it.
fn lister(back: Sender<Cmd>) -> Sender<Look> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let mut wlan: Option<Wlan> = None;
        while let Ok(look) = rx.recv() {
            if wlan.is_none() {
                wlan = Wlan::open(false);
            }
            let answer = match &wlan {
                None => Cmd::Listed(Networks::Unavailable, false),
                Some(w) => {
                    let list = w.list();
                    let scan = matches!(look, Look::Fresh)
                        && list != Networks::NeedsLocation
                        && w.scan() == ERROR_SUCCESS.0;
                    Cmd::Listed(list, scan)
                }
            };
            if back.send(answer).is_err() {
                return;
            }
        }
    });
    tx
}

/// Saved networks shown in place of the networks in range, at most.
const STAND_IN_ROWS: usize = 10;
/// How long the list may take before the saved networks are shown instead.
const LIST_WAIT: Duration = Duration::from_millis(1200);

/// A connection this app asked for and Windows has not answered yet.
struct Pending {
    since: Instant,
    /// The profile saved for it, to remove again if it does not connect.
    made: Option<String>,
    keyed: bool,
}

/// How long Windows gets to finish a connection before it counts as failed.
const CONNECT_WAIT: Duration = Duration::from_secs(25);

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
        ssid: n.dot11Ssid.ucSSID[..len].to_vec(),
        lock: lock_of(n),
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

/// How long a network stays listed after Windows stops naming it.
const REMEMBER: Duration = Duration::from_secs(25);
/// How long after a connection changes the list is asked for again.
const LOOK_AGAIN: Duration = Duration::from_secs(3);
/// A list asked for this recently means the page is probably still open.
const PAGE_RECENT: Duration = Duration::from_secs(90);

/// While a connection is being made or dropped Windows names only the
/// network concerned (seen on this PC: one network where there had been
/// seven a moment before). So a network seen within `keep` stays listed,
/// after the ones Windows does name. `seen` is brought up to date.
pub(crate) fn remembered(
    fresh: Vec<Network>,
    seen: &mut Vec<(Network, Instant)>,
    now: Instant,
    keep: Duration,
) -> Vec<Network> {
    seen.retain(|(old, at)| {
        now.duration_since(*at) <= keep && !fresh.iter().any(|n| n.name == old.name)
    });
    let mut rows = fresh.clone();
    rows.extend(seen.iter().map(|(old, _)| Network {
        connected: false,
        ..old.clone()
    }));
    seen.extend(fresh.into_iter().map(|n| (n, now)));
    tidy(rows)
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
        let mut pending: Option<Pending> = None;
        let looker = lister(own.clone());
        // The listing thread has been asked and has not answered.
        let mut looking = false;
        // When the list was asked for, until it or its stand-in is shown.
        let mut asked: Option<Instant> = None;
        // Shown in place of the networks in range while Windows keeps
        // those back.
        let stand_in = |wlan: &Option<Wlan>, last: &Option<String>| -> Vec<Network> {
            wlan.as_ref().map_or_else(Vec::new, |w| {
                let mut rows = saved_rows(w.saved(), connected_name().as_deref(), last.as_deref());
                // Room is left under them for the line that says why.
                rows.truncate(STAND_IN_ROWS);
                rows
            })
        };
        // Networks lately in range, and when each was last named.
        let mut seen: Vec<(Network, Instant)> = Vec::new();
        // The list on screen is the saved networks only.
        let mut limited = false;
        // When the page last asked for the list.
        let mut page_asked: Option<Instant> = None;
        // When to ask for the list again by itself.
        let mut again: Option<Instant> = None;
        // The network this PC was last on.
        let mut last = name.clone();
        // The answer to a connection that did not happen.
        let failed = |wlan: &Option<Wlan>, p: Pending| {
            if let (Some(w), Some(made)) = (wlan, &p.made) {
                w.delete_profile(made);
            }
            out.send(Event::WifiFailed(if p.keyed {
                "Could not connect. Check the password."
            } else {
                "Could not connect"
            }));
        };
        loop {
            // "wait to receive the scan_complete notification or timeout
            // after 4 seconds" (WlanScan documentation).
            let scan_left = scanning.map(|s| Duration::from_secs(4).saturating_sub(s.elapsed()));
            let join_left = pending
                .as_ref()
                .map(|p| CONNECT_WAIT.saturating_sub(p.since.elapsed()));
            let list_left = asked.map(|a| LIST_WAIT.saturating_sub(a.elapsed()));
            let again_left = again.map(|a| a.saturating_duration_since(Instant::now()));
            let wait = [scan_left, join_left, list_left, again_left]
                .into_iter()
                .flatten()
                .min();
            let cmd = match wait {
                Some(left) => match rx.recv_timeout(left) {
                    Ok(cmd) => cmd,
                    Err(RecvTimeoutError::Timeout) => {
                        if pending
                            .as_ref()
                            .is_some_and(|p| p.since.elapsed() >= CONNECT_WAIT)
                        {
                            if let Some(p) = pending.take() {
                                failed(&wlan, p);
                            }
                        }
                        if again.is_some_and(|a| a <= Instant::now()) {
                            again = None;
                            if !looking && looker.send(Look::Fresh).is_ok() {
                                looking = true;
                            }
                        }
                        if asked.is_some_and(|a| a.elapsed() >= LIST_WAIT) {
                            asked = None;
                            let rows = stand_in(&wlan, &last);
                            if !rows.is_empty() {
                                limited = true;
                                out.send(Event::WifiLimited(true));
                                out.send(Event::Networks(Networks::List(rows)));
                            }
                        }
                        if scanning.is_some_and(|s| s.elapsed() >= Duration::from_secs(4)) {
                            Cmd::Scanned
                        } else {
                            continue;
                        }
                    }
                    Err(RecvTimeoutError::Disconnected) => return,
                },
                None => match rx.recv() {
                    Ok(cmd) => cmd,
                    Err(_) => return,
                },
            };
            match cmd {
                Cmd::Scan => {
                    if wlan.is_none() {
                        wlan = Wlan::open(true);
                    }
                    if wlan.is_none() {
                        out.send(Event::Networks(Networks::Unavailable));
                        continue;
                    }
                    page_asked = Some(Instant::now());
                    if looking {
                        // Still waiting on Windows. If it has been keeping
                        // the list back, the stand-in afresh; otherwise
                        // the list on screen stands until the answer.
                        let rows = if limited {
                            stand_in(&wlan, &last)
                        } else {
                            Vec::new()
                        };
                        if !rows.is_empty() {
                            limited = true;
                            out.send(Event::WifiLimited(true));
                            out.send(Event::Networks(Networks::List(rows)));
                        }
                    } else if looker.send(Look::Fresh).is_ok() {
                        looking = true;
                        asked = Some(Instant::now());
                    }
                }
                Cmd::Listed(list, scan) => {
                    looking = false;
                    asked = None;
                    let rows = if list == Networks::NeedsLocation {
                        stand_in(&wlan, &last)
                    } else {
                        Vec::new()
                    };
                    if rows.is_empty() {
                        limited = false;
                        out.send(Event::WifiLimited(false));
                        let list = match list {
                            Networks::List(fresh) => Networks::List(remembered(
                                fresh,
                                &mut seen,
                                Instant::now(),
                                REMEMBER,
                            )),
                            other => other,
                        };
                        out.send(Event::Networks(list));
                    } else {
                        limited = true;
                        out.send(Event::WifiLimited(true));
                        out.send(Event::Networks(Networks::List(rows)));
                    }
                    if scan {
                        scanning = Some(Instant::now());
                        out.send(Event::WifiScanning(true));
                    }
                }
                Cmd::Scanned => {
                    if scanning.take().is_some() {
                        out.send(Event::WifiScanning(false));
                        if !looking && looker.send(Look::Again).is_ok() {
                            looking = true;
                        }
                    }
                }
                Cmd::Connect(profile) => {
                    if wlan.is_none() {
                        wlan = Wlan::open(true);
                    }
                    let ok = wlan
                        .as_ref()
                        .is_some_and(|w| w.connect(&profile) == ERROR_SUCCESS.0);
                    if ok {
                        pending = Some(Pending {
                            since: Instant::now(),
                            made: None,
                            keyed: false,
                        });
                    } else {
                        out.send(Event::WifiFailed("Could not connect"));
                    }
                }
                Cmd::Join {
                    name,
                    ssid,
                    lock,
                    key,
                } => {
                    if wlan.is_none() {
                        wlan = Wlan::open(true);
                    }
                    let keyed = key.is_some();
                    let xml = profile_xml(&name, &ssid, lock, key.as_deref());
                    if let Some(key) = key {
                        wipe(key);
                    }
                    let (Some(w), Some(xml)) = (&wlan, xml) else {
                        out.send(Event::WifiFailed("Could not connect"));
                        continue;
                    };
                    if w.set_profile(xml) != ERROR_SUCCESS.0 {
                        out.send(Event::WifiFailed("Windows would not save this network"));
                        continue;
                    }
                    let p = Pending {
                        since: Instant::now(),
                        made: Some(name.clone()),
                        keyed,
                    };
                    if w.connect(&name) == ERROR_SUCCESS.0 {
                        pending = Some(p);
                    } else {
                        failed(&wlan, p);
                    }
                }
                Cmd::Disconnect => {
                    if wlan.is_none() {
                        wlan = Wlan::open(true);
                    }
                    let ok = wlan
                        .as_ref()
                        .is_some_and(|w| w.disconnect() == ERROR_SUCCESS.0);
                    if !ok {
                        out.send(Event::WifiFailed("Could not disconnect"));
                    }
                }
                Cmd::Done(reason) => {
                    if page_asked.is_some_and(|a| a.elapsed() < PAGE_RECENT) {
                        again = Some(Instant::now() + LOOK_AGAIN);
                    }
                    if let Some(p) = pending.take() {
                        if reason == WLAN_REASON_CODE_SUCCESS {
                            out.send(Event::WifiJoined);
                        } else {
                            failed(&wlan, p);
                        }
                    }
                    let now = connected_name();
                    if now != name {
                        name = now;
                        if name.is_some() {
                            last = name.clone();
                        }
                        out.send(Event::WifiName(name.clone()));
                    }
                }
                Cmd::Changed => {
                    let now = connected_name();
                    if now != name {
                        if page_asked.is_some_and(|a| a.elapsed() < PAGE_RECENT) {
                            again = Some(Instant::now() + LOOK_AGAIN);
                        }
                        name = now;
                        if name.is_some() {
                            last = name.clone();
                        }
                        out.send(Event::WifiName(name.clone()));
                    }
                }
            }
        }
    });
    tx
}

/// Read-only look at what the Wi-Fi service answers, for finding faults:
/// one line per fact, network names cut to two letters. With `cycle` it
/// also leaves the connected network and joins it again through its saved
/// profile (the PC is offline for a few seconds). With `profiles` it saves
/// a profile of each kind this app writes under a made-up name and removes
/// it again at once, to show Windows accepts them; nothing is joined.
pub fn probe(cycle: bool, profiles: bool) -> Vec<String> {
    let mut lines = Vec::new();
    let (tx, rx) = channel();
    if let Ok(mut slot) = NOTIFY.lock() {
        *slot = Some(tx);
    }
    let Some(w) = Wlan::open(true) else {
        lines.push("no Wi-Fi adapter, or the service did not answer".into());
        return lines;
    };
    let on = connected_name();
    let saved = w.saved();
    lines.push(format!(
        "saved networks: {}, connected to one of them: {}",
        saved.len(),
        on.as_ref().is_some_and(|n| saved.contains(n))
    ));
    // On a thread: Windows may hold this call while it asks the user about
    // location access.
    let (listed, answer) = channel();
    std::thread::spawn(move || {
        let _ = listed.send(Wlan::open(false).map(|w| w.list()));
    });
    match answer.recv_timeout(Duration::from_secs(3)) {
        Ok(Some(Networks::List(rows))) => {
            lines.push(format!("networks in range: {}", rows.len()));
            for n in &rows {
                let short: String = n.name.chars().take(2).collect();
                lines.push(format!(
                    "  {short}.. signal {:3} connected={} profile={} lock={:?}",
                    n.signal,
                    n.connected,
                    n.profile.is_some(),
                    n.lock
                ));
            }
        }
        Ok(other) => lines.push(format!("networks in range: {other:?}")),
        Err(_) => lines.push(
            "networks in range: no answer in 3 s (Windows may be asking about location)".into(),
        ),
    }
    let connected = on.filter(|n| saved.contains(n));
    if profiles {
        let name = "Crest Island probe";
        let kinds = [
            Lock::Open,
            Lock::Owe,
            Lock::Wpa { tkip: true },
            Lock::Wpa2 { tkip: false },
            Lock::Wpa3,
        ];
        for lock in kinds {
            let key = lock.asks_key().then_some("probe-key-12345");
            let saved = profile_xml(name, name.as_bytes(), lock, key).map(|xml| w.set_profile(xml));
            let removed = w.delete_profile(name);
            lines.push(format!(
                "profile {lock:?}: saved code {saved:?}, removed code {removed}"
            ));
        }
    }
    if !cycle {
        return lines;
    }
    let Some(profile) = connected else {
        lines.push("not on a network with a saved profile: nothing to try".into());
        return lines;
    };
    let wait = |what: &str, secs: u64, lines: &mut Vec<String>| {
        let until = Instant::now() + Duration::from_secs(secs);
        loop {
            let left = until.saturating_duration_since(Instant::now());
            match rx.recv_timeout(left) {
                Ok(Cmd::Changed) if what == "disconnect" => {
                    lines.push("  Windows reported: disconnected".into());
                    return true;
                }
                Ok(Cmd::Done(reason)) if what == "connect" => {
                    lines.push(format!(
                        "  Windows reported: connection done, reason {reason}"
                    ));
                    return reason == WLAN_REASON_CODE_SUCCESS;
                }
                Ok(_) => {}
                Err(_) => {
                    lines.push(format!(
                        "  no word from Windows about the {what} in {secs} s"
                    ));
                    return false;
                }
            }
        }
    };
    let t = Instant::now();
    lines.push(format!("disconnect: code {}", w.disconnect()));
    wait("disconnect", 6, &mut lines);
    lines.push(format!("  after {:.1} s", t.elapsed().as_secs_f64()));
    std::thread::sleep(Duration::from_millis(1500));
    let t = Instant::now();
    lines.push(format!("connect: code {}", w.connect(&profile)));
    let back = wait("connect", 25, &mut lines);
    lines.push(format!(
        "  after {:.1} s, back on the network: {back}",
        t.elapsed().as_secs_f64()
    ));
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    fn net(name: &str, signal: u8, connected: bool, profile: bool) -> Network {
        Network {
            name: name.into(),
            ssid: name.as_bytes().to_vec(),
            lock: Lock::Wpa2 { tkip: false },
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

    #[test]
    fn networks_stay_listed_while_windows_names_only_the_one_being_joined() {
        let t0 = Instant::now();
        let mut seen = Vec::new();
        let full = vec![
            net("Home", 60, true, true),
            net("Cafe", 90, false, false),
            net("Office", 40, false, true),
        ];
        let rows = remembered(full, &mut seen, t0, Duration::from_secs(25));
        assert_eq!(rows.len(), 3);
        // Joining Office: Windows names only that one for a while.
        let during = vec![net("Office", 40, true, true)];
        let rows = remembered(
            during.clone(),
            &mut seen,
            t0 + Duration::from_secs(2),
            Duration::from_secs(25),
        );
        let names: Vec<&str> = rows.iter().map(|n| n.name.as_str()).collect();
        assert_eq!(names, ["Office", "Home", "Cafe"]);
        // Only the one Windows calls connected is shown as connected.
        assert_eq!(rows.iter().filter(|n| n.connected).count(), 1);
        // A network not named for longer than that has gone.
        let rows = remembered(
            during,
            &mut seen,
            t0 + Duration::from_secs(40),
            Duration::from_secs(25),
        );
        assert_eq!(rows.len(), 1);
    }

    #[test]
    fn saved_networks_stand_in_with_the_connected_one_first() {
        let rows = saved_rows(
            vec!["Cafe".into(), "Home".into(), "Office".into()],
            Some("Home"),
            Some("Home"),
        );
        let names: Vec<&str> = rows.iter().map(|n| n.name.as_str()).collect();
        assert_eq!(names, ["Home", "Cafe", "Office"]);
        assert!(rows[0].connected && !rows[1].connected);
        // Each can be joined through its profile; none asks for a password.
        assert!(rows
            .iter()
            .all(|n| n.profile.as_deref() == Some(n.name.as_str())));
        assert!(saved_rows(Vec::new(), Some("Home"), None).is_empty());
        // After leaving a network it stays first, ready to be joined again.
        let left = saved_rows(
            vec!["Cafe".into(), "Home".into(), "Office".into()],
            None,
            Some("Office"),
        );
        assert_eq!(left[0].name, "Office");
        assert!(left.iter().all(|n| !n.connected));
    }

    #[test]
    fn a_password_must_fit_the_kind_of_network() {
        let wpa2 = Lock::Wpa2 { tkip: false };
        assert!(wpa2.key_fits("eightchr"));
        assert!(!wpa2.key_fits("seven77"));
        assert!(wpa2.key_fits(&"a".repeat(63)));
        assert!(!wpa2.key_fits(&"g".repeat(64)));
        assert!(wpa2.key_fits(&"0aF9".repeat(16)));
        assert!(!Lock::Wpa3.key_fits(&"0aF9".repeat(16)));
        assert!(!wpa2.key_fits("p\u{e4}ssword1"));
        assert!(!Lock::Open.key_fits("anything1"));
        assert!(wpa2.asks_key() && Lock::Wpa3.asks_key() && !Lock::Owe.asks_key());
        assert!(Lock::Open.joinable() && !Lock::Other.joinable());
    }

    #[test]
    fn the_profile_names_the_network_and_escapes_what_is_typed() {
        let xml = profile_xml(
            "Caf\u{e9} & <Bar>",
            "Caf\u{e9} & <Bar>".as_bytes(),
            Lock::Wpa3,
            Some("p<a>&\"'ss1"),
        )
        .unwrap();
        assert!(xml.contains("<name>Caf\u{e9} &amp; &lt;Bar&gt;</name>"));
        assert!(xml.contains("<hex>436166C3A92026203C4261723E</hex>"));
        assert!(
            xml.contains("<authentication>WPA3SAE</authentication><encryption>AES</encryption>")
        );
        assert!(xml.contains("<keyType>passPhrase</keyType>"));
        assert!(xml.contains("<keyMaterial>p&lt;a&gt;&amp;&quot;&apos;ss1</keyMaterial>"));
        assert!(xml.contains("<connectionMode>auto</connectionMode>"));
        // A password that does not fit, or none where one is wanted: no profile.
        assert!(profile_xml("Home", b"Home", Lock::Wpa2 { tkip: false }, Some("short")).is_none());
        assert!(profile_xml("Home", b"Home", Lock::Wpa2 { tkip: false }, None).is_none());
        assert!(profile_xml("Home", b"Home", Lock::Other, Some("password1")).is_none());
        // An open network: no key, and it does not reconnect by itself.
        let open = profile_xml("Free", b"Free", Lock::Open, None).unwrap();
        assert!(open.contains("<authentication>open</authentication><encryption>none</encryption>"));
        assert!(
            open.contains("<connectionMode>manual</connectionMode>") && !open.contains("sharedKey")
        );
        let hex = profile_xml(
            "Home",
            b"Home",
            Lock::Wpa { tkip: true },
            Some(&"0aF9".repeat(16)),
        )
        .unwrap();
        assert!(
            hex.contains("<keyType>networkKey</keyType>")
                && hex.contains("<encryption>TKIP</encryption>")
        );
    }
}
