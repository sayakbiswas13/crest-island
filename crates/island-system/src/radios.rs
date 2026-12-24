//! Wi-Fi and Bluetooth radios.
//! <https://learn.microsoft.com/uwp/api/windows.devices.radios.radio>
//!
//! Reading and watching state needs no permission; changing it requires
//! `RequestAccessAsync` to answer `Allowed` first.

use std::sync::mpsc::{channel, Sender};
use std::time::Duration;

use windows::Devices::Radios::{
    Radio, RadioAccessStatus, RadioKind as WinKind, RadioState as WinState,
};
use windows::Foundation::TypedEventHandler;

use crate::wait::{init_com, wait};
use crate::{Event, Out};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RadioKind {
    Wifi,
    Bluetooth,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RadioState {
    On,
    Off,
    /// No such radio, or it is disabled by hardware or policy.
    Unavailable,
}

pub(crate) enum Cmd {
    Set(RadioKind, bool),
    Changed,
}

const KINDS: [RadioKind; 2] = [RadioKind::Wifi, RadioKind::Bluetooth];

fn state_of(radio: Option<&Radio>) -> RadioState {
    match radio.and_then(|r| r.State().ok()) {
        Some(WinState::On) => RadioState::On,
        Some(WinState::Off) => RadioState::Off,
        _ => RadioState::Unavailable,
    }
}

fn find(tx: &Sender<Cmd>) -> [Option<Radio>; 2] {
    let mut found = [None, None];
    let Some(list) = wait(Radio::GetRadiosAsync(), Duration::from_secs(5)) else {
        return found;
    };
    for radio in &list {
        let slot = match radio.Kind() {
            Ok(WinKind::WiFi) => 0,
            Ok(WinKind::Bluetooth) => 1,
            _ => continue,
        };
        if found[slot].is_some() {
            continue;
        }
        let tx = tx.clone();
        let _ = radio.StateChanged(&TypedEventHandler::new(move |_, _| {
            let _ = tx.send(Cmd::Changed);
            Ok(())
        }));
        found[slot] = Some(radio);
    }
    found
}

pub(crate) fn start(out: Out) -> Sender<Cmd> {
    let (tx, rx) = channel::<Cmd>();
    let own = tx.clone();
    std::thread::spawn(move || {
        init_com();
        let radios = find(&own);
        let report = |radios: &[Option<Radio>; 2]| {
            for (i, kind) in KINDS.into_iter().enumerate() {
                out.send(Event::Radio(kind, state_of(radios[i].as_ref())));
            }
        };
        report(&radios);
        let mut allowed = false;
        while let Ok(cmd) = rx.recv() {
            match cmd {
                Cmd::Changed => report(&radios),
                Cmd::Set(kind, on) => {
                    let i = if kind == RadioKind::Wifi { 0 } else { 1 };
                    let Some(radio) = radios[i].as_ref() else {
                        out.send(Event::RadioFailed(kind, "Not available"));
                        continue;
                    };
                    if !allowed {
                        // May show Windows' own consent prompt the first time.
                        allowed = wait(Radio::RequestAccessAsync(), Duration::from_secs(30))
                            == Some(RadioAccessStatus::Allowed);
                    }
                    let wanted = if on { WinState::On } else { WinState::Off };
                    let done = allowed
                        && wait(radio.SetStateAsync(wanted), Duration::from_secs(8))
                            == Some(RadioAccessStatus::Allowed);
                    if !done {
                        out.send(Event::RadioFailed(
                            kind,
                            if allowed {
                                "Windows refused"
                            } else {
                                "Not allowed"
                            },
                        ));
                    }
                    // Always confirm the real state (hardware may override).
                    out.send(Event::Radio(kind, state_of(Some(radio))));
                }
            }
        }
    });
    tx
}
