//! Quick settings Windows lets an app read or switch: the mobile hotspot
//! and energy saver.
//!
//! Hotspot: `NetworkOperatorTetheringManager`, made from the profile of the
//! connection that has internet. The class raises no change event, so the
//! state is read on request (when the control center opens) and after a
//! switch. The docs ask for the `wiFiControl` device capability (declared
//! in `packaging/AppxManifest.xml`) and recommend stopping before starting.
//! <https://learn.microsoft.com/uwp/api/windows.networking.networkoperators.networkoperatortetheringmanager>
//!
//! Energy saver: `SYSTEM_POWER_STATUS.SystemStatusFlag`, 1 when it is on.
//! Windows documents no way for an app to switch it.
//! <https://learn.microsoft.com/windows/win32/api/winbase/ns-winbase-system_power_status>

//!
//! Power mode (best efficiency / balanced / best performance): UNOFFICIAL.
//! Windows documents power plans but not the mode its own Settings page
//! switches; that goes through two functions `powrprof.dll` exports without
//! documentation, `PowerGetEffectiveOverlayScheme(GUID*)` and
//! `PowerSetActiveOverlayScheme(const GUID*)`, both returning a Win32 error
//! code. They are looked up by name at run time: where either is missing or
//! answers with a mode this file does not know, the control is left out.

use std::sync::mpsc::{channel, Sender};
use std::thread::sleep;
use std::time::Duration;

use windows::Networking::Connectivity::NetworkInformation;
use windows::Networking::NetworkOperators::{
    NetworkOperatorTetheringManager, TetheringCapability, TetheringOperationStatus,
    TetheringOperationalState,
};
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};

use crate::wait::{init_com, wait};
use crate::{Event, Out, RadioState};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QuickState {
    /// `Unavailable` when this PC cannot share its connection right now
    /// (no internet connection, no suitable adapter, or policy).
    pub hotspot: RadioState,
    pub energy_saver: bool,
    /// 0 best efficiency, 1 balanced, 2 best performance; `None` when it
    /// cannot be read.
    pub power_mode: Option<u8>,
}

pub(crate) enum Cmd {
    Refresh,
    Hotspot(bool),
    PowerMode(u8),
}

/// The three modes of Windows 11's "Power mode" setting, in order.
const MODES: [windows::core::GUID; 3] = [
    windows::core::GUID::from_u128(0x961cc777_2547_4f9d_8174_7d86181b8a7a),
    windows::core::GUID::from_u128(0),
    windows::core::GUID::from_u128(0xded574b5_45a0_4f42_8737_46345c09c238),
];

fn overlay(name: windows::core::PCSTR) -> Option<unsafe extern "system" fn() -> isize> {
    use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
    // SAFETY: a constant, null-terminated library name; the library is one
    // of Windows' own and stays loaded for the life of the process.
    let lib = unsafe { LoadLibraryW(windows::core::w!("powrprof.dll")) }.ok()?;
    // SAFETY: `name` is a constant, null-terminated string.
    unsafe { GetProcAddress(lib, name) }
}

fn power_mode() -> Option<u8> {
    let f = overlay(windows::core::s!("PowerGetEffectiveOverlayScheme"))?;
    let mut mode = windows::core::GUID::zeroed();
    // SAFETY: the export takes one pointer to a GUID it fills in and
    // returns a Win32 error code (see the note at the top of this file).
    let status = unsafe {
        let f: unsafe extern "system" fn(*mut windows::core::GUID) -> u32 = std::mem::transmute(f);
        f(&mut mode)
    };
    if status != 0 {
        return None;
    }
    MODES.iter().position(|m| *m == mode).map(|i| i as u8)
}

fn set_power_mode(mode: u8) -> Result<(), &'static str> {
    let guid = MODES.get(usize::from(mode)).ok_or("Unknown power mode")?;
    let f = overlay(windows::core::s!("PowerSetActiveOverlayScheme"))
        .ok_or("Power mode is not available")?;
    // SAFETY: the export takes one pointer to a GUID it only reads and
    // returns a Win32 error code.
    let status = unsafe {
        let f: unsafe extern "system" fn(*const windows::core::GUID) -> u32 =
            std::mem::transmute(f);
        f(guid)
    };
    if status == 0 {
        Ok(())
    } else {
        Err("Could not change the power mode")
    }
}

/// Set the power mode to what it already is, to learn whether Windows
/// accepts the call without changing anything. For `--power-mode-check`.
pub fn power_mode_check() -> Result<u8, &'static str> {
    let now = power_mode().ok_or("Power mode cannot be read")?;
    set_power_mode(now)?;
    Ok(now)
}

/// Put the PC to sleep. Returns when it wakes, so call it off the UI thread.
/// <https://learn.microsoft.com/windows/win32/api/powrprof/nf-powrprof-setsuspendstate>
pub fn sleep_now() {
    // SAFETY: three plain flags: sleep rather than hibernate, do not force,
    // leave wake events on.
    unsafe {
        let _ = windows::Win32::System::Power::SetSuspendState(0, 0, 0);
    }
}

fn manager() -> Option<NetworkOperatorTetheringManager> {
    let profile = NetworkInformation::GetInternetConnectionProfile().ok()?;
    let able =
        NetworkOperatorTetheringManager::GetTetheringCapabilityFromConnectionProfile(&profile)
            .ok()?;
    if able != TetheringCapability::Enabled {
        return None;
    }
    NetworkOperatorTetheringManager::CreateFromConnectionProfile(&profile).ok()
}

/// `None` while Windows is still switching.
fn hotspot_of(m: &NetworkOperatorTetheringManager) -> Option<RadioState> {
    match m.TetheringOperationalState().ok()? {
        TetheringOperationalState::On => Some(RadioState::On),
        TetheringOperationalState::Off => Some(RadioState::Off),
        TetheringOperationalState::InTransition => None,
        _ => Some(RadioState::Unavailable),
    }
}

fn energy_saver() -> bool {
    let mut s = SYSTEM_POWER_STATUS::default();
    // SAFETY: valid out pointer to a correctly sized struct.
    unsafe { GetSystemPowerStatus(&mut s) }.is_ok() && s.SystemStatusFlag == 1
}

fn read() -> QuickState {
    let hotspot = match manager() {
        // A switch in progress settles within a few seconds.
        Some(m) => (0..12)
            .find_map(|_| {
                let state = hotspot_of(&m);
                if state.is_none() {
                    sleep(Duration::from_millis(250));
                }
                state
            })
            .unwrap_or(RadioState::Unavailable),
        None => RadioState::Unavailable,
    };
    QuickState {
        hotspot,
        energy_saver: energy_saver(),
        power_mode: power_mode(),
    }
}

fn switch(on: bool) -> Result<(), &'static str> {
    let m = manager().ok_or("Hotspot is not available")?;
    let op = if on {
        m.StartTetheringAsync()
    } else {
        m.StopTetheringAsync()
    };
    let result = wait(op, Duration::from_secs(15)).ok_or("Hotspot did not answer")?;
    match result.Status() {
        Ok(TetheringOperationStatus::Success) => Ok(()),
        _ => Err("Could not switch the hotspot"),
    }
}

pub(crate) fn start(out: Out) -> Sender<Cmd> {
    let (tx, rx) = channel::<Cmd>();
    std::thread::spawn(move || {
        init_com();
        out.send(Event::Quick(read()));
        while let Ok(cmd) = rx.recv() {
            let done = match cmd {
                Cmd::Hotspot(on) => switch(on),
                Cmd::PowerMode(mode) => set_power_mode(mode),
                Cmd::Refresh => Ok(()),
            };
            if let Err(why) = done {
                out.send(Event::QuickFailed(why));
            }
            out.send(Event::Quick(read()));
        }
    });
    tx
}

/// Whether one of Windows' own programs is present in System32 (they are
/// started by name, so a missing one must be noticed first).
pub fn system_program(name: &str) -> Option<std::path::PathBuf> {
    let root = std::env::var_os("SystemRoot")?;
    let path = std::path::Path::new(&root).join("System32").join(name);
    path.is_file().then_some(path)
}
