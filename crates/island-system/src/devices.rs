//! Paired Bluetooth devices and whether each is connected, kept current by
//! device watchers (classic and low energy), not by polling.
//! <https://learn.microsoft.com/uwp/api/windows.devices.enumeration.devicewatcher>
//! <https://learn.microsoft.com/windows/apps/develop/devices-sensors/device-information-properties>
//!
//! Windows documents no way for an app to connect or disconnect a paired
//! audio device on demand, so this is read-only.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use windows::core::{IInspectable, Interface, HSTRING};
use windows::Devices::Bluetooth::{BluetoothDevice, BluetoothLEDevice};
use windows::Devices::Enumeration::{
    DeviceInformation, DeviceInformationKind, DeviceInformationUpdate, DeviceWatcher,
};
use windows::Foundation::{IReference, TypedEventHandler};
use windows_collections::{IIterable, IMapView};

use crate::wait::init_com;
use crate::{Event, Out};

const CONNECTED: &str = "System.Devices.Aep.IsConnected";

/// A paired Bluetooth device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    pub name: String,
    pub connected: bool,
}

type Known = Arc<Mutex<BTreeMap<String, Device>>>;

fn connected(props: windows::core::Result<IMapView<HSTRING, IInspectable>>) -> Option<bool> {
    let value = props.ok()?.Lookup(&HSTRING::from(CONNECTED)).ok()?;
    value.cast::<IReference<bool>>().ok()?.Value().ok()
}

/// Connected first, then by name; one row per name (a device paired both
/// ways is listed by both watchers).
pub(crate) fn rows(known: &BTreeMap<String, Device>) -> Vec<Device> {
    let mut out: Vec<Device> = Vec::new();
    for d in known.values() {
        match out.iter_mut().find(|o| o.name == d.name) {
            Some(same) => same.connected |= d.connected,
            None => out.push(d.clone()),
        }
    }
    out.sort_by_key(|d| (!d.connected, d.name.to_lowercase()));
    out
}

fn report(known: &Known, out: &Out) {
    if let Ok(known) = known.lock() {
        out.send(Event::Devices(rows(&known)));
    }
}

fn watch(
    selector: windows::core::Result<HSTRING>,
    known: &Known,
    out: &Out,
) -> Option<DeviceWatcher> {
    let wanted: IIterable<HSTRING> = vec![HSTRING::from(CONNECTED)].into();
    let watcher = DeviceInformation::CreateWatcherWithKindAqsFilterAndAdditionalProperties(
        &selector.ok()?,
        &wanted,
        DeviceInformationKind::AssociationEndpoint,
    )
    .ok()?;
    let (k, o) = (known.clone(), out.clone());
    watcher
        .Added(&TypedEventHandler::<DeviceWatcher, DeviceInformation>::new(
            move |_, info| {
                if let Some(info) = info.as_ref() {
                    let name = info.Name()?.to_string_lossy();
                    if !name.is_empty() {
                        let device = Device {
                            name,
                            connected: connected(info.Properties()).unwrap_or(false),
                        };
                        if let Ok(mut known) = k.lock() {
                            known.insert(info.Id()?.to_string_lossy(), device);
                        }
                        report(&k, &o);
                    }
                }
                Ok(())
            },
        ))
        .ok()?;
    let (k, o) = (known.clone(), out.clone());
    watcher
        .Updated(
            &TypedEventHandler::<DeviceWatcher, DeviceInformationUpdate>::new(move |_, update| {
                if let Some(update) = update.as_ref() {
                    // Only changed properties are present.
                    if let Some(now) = connected(update.Properties()) {
                        let id = update.Id()?.to_string_lossy();
                        let mut changed = false;
                        if let Ok(mut known) = k.lock() {
                            if let Some(d) = known.get_mut(&id) {
                                changed = d.connected != now;
                                d.connected = now;
                            }
                        }
                        if changed {
                            report(&k, &o);
                        }
                    }
                }
                Ok(())
            }),
        )
        .ok()?;
    let (k, o) = (known.clone(), out.clone());
    watcher
        .Removed(
            &TypedEventHandler::<DeviceWatcher, DeviceInformationUpdate>::new(move |_, update| {
                if let Some(update) = update.as_ref() {
                    let id = update.Id()?.to_string_lossy();
                    let gone = k.lock().is_ok_and(|mut known| known.remove(&id).is_some());
                    if gone {
                        report(&k, &o);
                    }
                }
                Ok(())
            }),
        )
        .ok()?;
    watcher.Start().ok()?;
    Some(watcher)
}

pub(crate) fn start(out: Out) {
    std::thread::spawn(move || {
        init_com();
        let known: Known = Arc::default();
        let watchers = [
            watch(
                BluetoothDevice::GetDeviceSelectorFromPairingState(true),
                &known,
                &out,
            ),
            watch(
                BluetoothLEDevice::GetDeviceSelectorFromPairingState(true),
                &known,
                &out,
            ),
        ];
        // An empty list is still a report (nothing is paired).
        report(&known, &out);
        // The watchers deliver on Windows' threads; this thread only has to
        // keep them alive for the life of the process.
        loop {
            std::thread::park();
            let _ = &watchers;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_merge_duplicates_and_put_connected_first() {
        let mut known = BTreeMap::new();
        for (id, name, connected) in [
            ("a", "Mouse", false),
            ("b", "Buds", false),
            ("c", "Buds", true),
            ("d", "keyboard", true),
        ] {
            known.insert(
                id.to_string(),
                Device {
                    name: name.into(),
                    connected,
                },
            );
        }
        let list = rows(&known);
        let names: Vec<(&str, bool)> = list
            .iter()
            .map(|d| (d.name.as_str(), d.connected))
            .collect();
        assert_eq!(
            names,
            [("Buds", true), ("keyboard", true), ("Mouse", false)]
        );
    }
}
