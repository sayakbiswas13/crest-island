//! Connect or disconnect a paired Bluetooth audio device on demand.
//!
//! Windows documents two requests for this, sent to the device's audio
//! driver: `KSPROPERTY_ONESHOT_RECONNECT` ("prompt the audio driver to
//! attempt to connect to the Bluetooth audio device") and
//! `KSPROPERTY_ONESHOT_DISCONNECT`, both in the set `KSPROPSETID_BtAudio`:
//! a Get request on the filter, with no value.
//! <https://learn.microsoft.com/windows-hardware/drivers/audio/kspropsetid-btaudio>
//! <https://learn.microsoft.com/windows-hardware/drivers/audio/ksproperty-oneshot-reconnect>
//! The set's GUID and the two numbers are from the SDK's `ksmedia.h` (the
//! pages do not print them). "A successful request means that the driver
//! made an attempt", not that it worked: the device watchers say what
//! became of it.
//!
//! The pages do not say how a program reaches the filter. The route here:
//! each sound endpoint's device topology names the device it is connected
//! to (`IConnector::GetDeviceIdConnectedTo`, whose id "can be used as an
//! input parameter to the IMMDeviceEnumerator::GetDevice method"), and that
//! device is asked for `IKsControl`. Proven on a real headset, not stated.
//!
//! Only audio has this. A mouse or keyboard connects by itself, and
//! Windows documents nothing to ask of it.

use windows::core::{GUID, PCWSTR};
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::Media::Audio::{
    eAll, IDeviceTopology, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator, DEVICE_STATE,
    DEVICE_STATEMASK_ALL,
};
use windows::Win32::Media::KernelStreaming::{
    IKsControl, KSIDENTIFIER, KSIDENTIFIER_0, KSIDENTIFIER_0_0, KSPROPERTY_TYPE_GET,
};
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_ALL, STGM_READ};

/// `KSPROPSETID_BtAudio` (ksmedia.h).
const BT_AUDIO: GUID = GUID::from_u128(0x7FA06C40_B8F6_4C7E_8556_E8C33A12E54D);
/// `KSPROPERTY_ONESHOT_RECONNECT` and `KSPROPERTY_ONESHOT_DISCONNECT`.
const RECONNECT: u32 = 0;
const DISCONNECT: u32 = 1;

/// The device container an endpoint belongs to (`DEVPKEY_Device_ContainerId`)
/// and the name of the device behind it (`PKEY_DeviceInterface_FriendlyName`).
/// <https://learn.microsoft.com/windows/win32/coreaudio/device-properties>
const CONTAINER: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0x8c7ed206_3f8a_4827_b3ab_ae9e1faefc6c),
    pid: 2,
};
const INTERFACE_NAME: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0x026e516e_b814_414b_83cd_856d6fef4822),
    pid: 2,
};

/// One Bluetooth audio driver filter: whose it is, and its device id.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Filter {
    pub container: String,
    pub name: String,
    pub id: String,
}

/// A container id as plain lowercase hex with dashes, however it was
/// written ("{8C7E...}" from a property store, "8C7E..." from a GUID).
pub(crate) fn plain(container: &str) -> String {
    container
        .trim()
        .trim_start_matches('{')
        .trim_end_matches('}')
        .to_ascii_lowercase()
}

/// Whether a device id names a Bluetooth audio driver (classic audio is
/// enumerated by BTHENUM, hands-free by BTHHFENUM).
pub(crate) fn is_bluetooth(id: &str) -> bool {
    let id = id.to_ascii_lowercase();
    id.contains("bthenum") || id.contains("bthhfenum")
}

/// Whether a filter belongs to a paired device: by container when both
/// sides know one, else by name.
pub(crate) fn belongs(filter: &Filter, container: &str, name: &str) -> bool {
    let container = plain(container);
    if !container.is_empty() && !filter.container.is_empty() {
        filter.container == container
    } else {
        !name.is_empty() && filter.name.eq_ignore_ascii_case(name)
    }
}

fn enumerator() -> Option<IMMDeviceEnumerator> {
    // SAFETY: plain COM creation on a thread with COM initialised.
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }.ok()
}

/// The device ids an endpoint's topology is connected to.
fn connected_ids(endpoint: &IMMDevice) -> Vec<String> {
    let mut ids = Vec::new();
    // SAFETY: plain COM calls; each returned string is copied, then freed
    // as the documentation asks.
    unsafe {
        let Ok(topology) = endpoint.Activate::<IDeviceTopology>(CLSCTX_ALL, None) else {
            return ids;
        };
        for i in 0..topology.GetConnectorCount().unwrap_or(0) {
            let Ok(connector) = topology.GetConnector(i) else {
                continue;
            };
            if let Ok(id) = connector.GetDeviceIdConnectedTo() {
                if let Ok(text) = id.to_string() {
                    if !ids.contains(&text) {
                        ids.push(text);
                    }
                }
                CoTaskMemFree(Some(id.0 as *const _));
            }
        }
    }
    ids
}

/// Every Bluetooth audio filter on this PC, connected or not. Read-only.
pub(crate) fn filters() -> Vec<Filter> {
    let mut found: Vec<Filter> = Vec::new();
    let Some(e) = enumerator() else {
        return found;
    };
    // SAFETY: plain COM calls on objects owned here.
    unsafe {
        let Ok(list) = e.EnumAudioEndpoints(eAll, DEVICE_STATE(DEVICE_STATEMASK_ALL)) else {
            return found;
        };
        for i in 0..list.GetCount().unwrap_or(0) {
            let Ok(endpoint) = list.Item(i) else {
                continue;
            };
            let Ok(store) = endpoint.OpenPropertyStore(STGM_READ) else {
                continue;
            };
            let read = |key: &PROPERTYKEY| {
                store
                    .GetValue(key)
                    .map(|value| value.to_string())
                    .unwrap_or_default()
            };
            let (container, name) = (plain(&read(&CONTAINER)), read(&INTERFACE_NAME));
            for id in connected_ids(&endpoint) {
                if is_bluetooth(&id) && !found.iter().any(|f| f.id == id) {
                    found.push(Filter {
                        container: container.clone(),
                        name: name.clone(),
                        id,
                    });
                }
            }
        }
    }
    found
}

/// Ask the audio drivers of one paired device to connect or disconnect.
/// `Ok(n)`: n drivers took the request (an attempt, not a result).
pub(crate) fn ask(container: &str, name: &str, connect: bool) -> Result<usize, &'static str> {
    let mine: Vec<Filter> = filters()
        .into_iter()
        .filter(|f| belongs(f, container, name))
        .collect();
    if mine.is_empty() {
        return Err("Only audio devices can be connected from here");
    }
    let e = enumerator().ok_or("Sound devices could not be read")?;
    let request = KSIDENTIFIER {
        Anonymous: KSIDENTIFIER_0 {
            Anonymous: KSIDENTIFIER_0_0 {
                Set: BT_AUDIO,
                Id: if connect { RECONNECT } else { DISCONNECT },
                Flags: KSPROPERTY_TYPE_GET,
            },
        },
    };
    let mut taken = 0;
    for filter in &mine {
        let wide: Vec<u16> = filter.id.encode_utf16().chain(std::iter::once(0)).collect();
        // SAFETY: the id is null-terminated and outlives the call; the
        // request is a complete KSPROPERTY with no value, as documented.
        unsafe {
            let Ok(device) = e.GetDevice(PCWSTR(wide.as_ptr())) else {
                continue;
            };
            let Ok(control) = device.Activate::<IKsControl>(CLSCTX_ALL, None) else {
                continue;
            };
            let mut returned = 0u32;
            if control
                .KsProperty(
                    &request,
                    std::mem::size_of::<KSIDENTIFIER>() as u32,
                    std::ptr::null_mut(),
                    0,
                    &mut returned,
                )
                .is_ok()
            {
                taken += 1;
            }
        }
    }
    if taken == 0 {
        Err("Windows could not reach the device")
    } else {
        Ok(taken)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn filter(container: &str, name: &str) -> Filter {
        Filter {
            container: container.into(),
            name: name.into(),
            id: "x".into(),
        }
    }

    #[test]
    fn container_ids_compare_however_they_are_written() {
        assert_eq!(
            plain("{8C7ED206-3F8A-4827-B3AB-AE9E1FAEFC6C}"),
            plain("8c7ed206-3f8a-4827-b3ab-ae9e1faefc6c")
        );
    }

    #[test]
    fn only_bluetooth_drivers_are_asked() {
        assert!(is_bluetooth(
            r"{2}.\\?\bthenum#{0000110b-0000-1000-8000-00805f9b34fb}_vid&0001#global"
        ));
        assert!(is_bluetooth(r"{2}.\\?\BTHHFENUM#bthhfpaudio#x"));
        assert!(!is_bluetooth(r"{2}.\\?\hdaudio#func_01&ven_10ec#x"));
        assert!(!is_bluetooth(r"{2}.\\?\usb#vid_046d&pid_0a44#x"));
    }

    #[test]
    fn a_filter_is_matched_by_container_first_then_by_name() {
        let buds = filter("aa-11", "Buds");
        assert!(belongs(&buds, "{AA-11}", "Renamed"));
        assert!(!belongs(&buds, "bb-22", "Buds"));
        // No container known on one side: the name decides.
        assert!(belongs(&buds, "", "buds"));
        assert!(belongs(&filter("", "Buds"), "aa-11", "Buds"));
        assert!(!belongs(&buds, "", ""));
    }
}
