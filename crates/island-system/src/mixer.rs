//! The sound mixer: which devices are the defaults, the microphone's input
//! level, and the volume of each app that has an audio session on the
//! default output device.
//!
//! Sessions: "maintains a collection of audio sessions that are active on the
//! audio device"; the enumerator may miss sessions created after it was made,
//! so the list is read afresh for every request rather than kept.
//! <https://learn.microsoft.com/windows/win32/api/audiopolicy/nf-audiopolicy-iaudiosessionmanager2-getsessionenumerator>
//! <https://learn.microsoft.com/windows/win32/api/audiopolicy/nn-audiopolicy-iaudiosessioncontrol2>
//! <https://learn.microsoft.com/windows/win32/api/audioclient/nn-audioclient-isimpleaudiovolume>
//!
//! The docs name two ways to an `ISimpleAudioVolume` (a stream's
//! `GetService`, or `GetSimpleAudioVolume` for this process's own sessions)
//! and do not state that a session control from the enumerator can be
//! queried for it. It can on this build; where the query fails that app is
//! simply left out of the list.
//!
//! Windows documents no way to change the default device (`MediaDevice` only
//! reads it and reports changes).
//! <https://learn.microsoft.com/uwp/api/windows.media.devices.mediadevice>
//! UNOFFICIAL, approved by the user on 2026-12-24: the switch goes through
//! the undocumented `IPolicyConfig` COM interface that Windows' own sound
//! settings use (declared below from its widely published layout; there is
//! no Microsoft page to cite). It runs in this process, needs no admin
//! rights and injects nothing. It may stop working after a Windows update:
//! every failure is reported as [`Event::SoundFailed`] and the list is read
//! again, so the page shows what Windows really has.
//!
//! Device and app names stay in memory; nothing here is logged.

use std::path::Path;
use std::sync::mpsc::{channel, Sender};

use windows::core::{Interface, GUID, PCWSTR, PWSTR};
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::{CloseHandle, S_OK};
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{
    eCapture, eCommunications, eConsole, eMultimedia, eRender, AudioSessionStateExpired, EDataFlow,
    ERole, IAudioSessionControl2, IAudioSessionManager2, IMMDevice, IMMDeviceEnumerator,
    ISimpleAudioVolume, MMDeviceEnumerator, DEVICE_STATE_ACTIVE,
};
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_ALL, STGM_READ};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};

use crate::wait::init_com;
use crate::{Event, Out};

/// One app with sound on the default output device.
#[derive(Clone, Debug, PartialEq)]
pub struct AppVolume {
    /// What to call it; also how it is addressed in commands.
    pub name: String,
    /// 0..=1, relative to the device volume.
    pub level: f32,
    pub muted: bool,
}

/// An active sound device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SoundDevice {
    pub name: String,
    /// Windows' endpoint id, for [`crate::System::set_default_sound_device`].
    pub id: String,
    pub default: bool,
}

mod policy {
    #![allow(non_snake_case, dead_code)]
    use windows::core::{interface, IUnknown, HRESULT, PCWSTR};
    use windows::Win32::Media::Audio::ERole;

    /// The undocumented policy interface: only `SetDefaultEndpoint` is called;
    /// the methods before it are declared to keep its place in the table.
    #[interface("f8679f50-850a-41cf-9c72-430f290290c8")]
    pub(super) unsafe trait IPolicyConfig: IUnknown {
        fn GetMixFormat(&self, id: PCWSTR, format: *mut *mut core::ffi::c_void) -> HRESULT;
        fn GetDeviceFormat(
            &self,
            id: PCWSTR,
            default: i32,
            format: *mut *mut core::ffi::c_void,
        ) -> HRESULT;
        fn ResetDeviceFormat(&self, id: PCWSTR) -> HRESULT;
        fn SetDeviceFormat(
            &self,
            id: PCWSTR,
            endpoint: *mut core::ffi::c_void,
            mix: *mut core::ffi::c_void,
        ) -> HRESULT;
        fn GetProcessingPeriod(
            &self,
            id: PCWSTR,
            default: i32,
            default_period: *mut i64,
            minimum_period: *mut i64,
        ) -> HRESULT;
        fn SetProcessingPeriod(&self, id: PCWSTR, period: *mut i64) -> HRESULT;
        fn GetShareMode(&self, id: PCWSTR, mode: *mut core::ffi::c_void) -> HRESULT;
        fn SetShareMode(&self, id: PCWSTR, mode: *mut core::ffi::c_void) -> HRESULT;
        fn GetPropertyValue(
            &self,
            id: PCWSTR,
            key: *const core::ffi::c_void,
            value: *mut core::ffi::c_void,
        ) -> HRESULT;
        fn SetPropertyValue(
            &self,
            id: PCWSTR,
            key: *const core::ffi::c_void,
            value: *mut core::ffi::c_void,
        ) -> HRESULT;
        fn SetDefaultEndpoint(&self, id: PCWSTR, role: ERole) -> HRESULT;
    }

    /// Whether the device became the default for `role`.
    ///
    /// # Safety
    /// `id` must point to a NUL-terminated string.
    pub(super) unsafe fn set_default_endpoint(
        policy: &IPolicyConfig,
        id: PCWSTR,
        role: ERole,
    ) -> bool {
        // SAFETY: the caller guarantees the string; a plain COM call.
        unsafe { policy.SetDefaultEndpoint(id, role) }.is_ok()
    }
}
use policy::IPolicyConfig;

const POLICY_CONFIG_CLIENT: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);

/// Make the device with this id the default for every role. False if any
/// step failed.
fn set_default(id: &str) -> bool {
    let wide: Vec<u16> = id.encode_utf16().chain(Some(0)).collect();
    // SAFETY: COM activation; `wide` is NUL-terminated and outlives the calls.
    unsafe {
        let Ok(policy) =
            CoCreateInstance::<_, IPolicyConfig>(&POLICY_CONFIG_CLIENT, None, CLSCTX_ALL)
        else {
            return false;
        };
        [eConsole, eMultimedia, eCommunications]
            .into_iter()
            .all(|role| policy::set_default_endpoint(&policy, PCWSTR(wide.as_ptr()), role))
    }
}

/// Sets the default output device to the one that already is the default:
/// proves the switch call works on this Windows build without changing
/// anything. `None` without an output device.
pub fn sound_switch_check() -> Option<bool> {
    init_com();
    // SAFETY: standard COM activation.
    let e: IMMDeviceEnumerator =
        unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }.ok()?;
    let id = device_id(&default_device(&e, eRender, eMultimedia)?)?;
    Some(set_default(&id))
}

fn device_id(device: &IMMDevice) -> Option<String> {
    // SAFETY: GetId returns a string the caller frees with CoTaskMemFree.
    unsafe {
        let raw = device.GetId().ok()?;
        let id = raw.to_string().ok();
        CoTaskMemFree(Some(raw.0 as *const _));
        id
    }
}

/// The active devices of one direction, the default one marked.
fn devices(e: &IMMDeviceEnumerator, flow: EDataFlow, role: ERole) -> Vec<SoundDevice> {
    let current = default_device(e, flow, role).and_then(|d| device_id(&d));
    let mut found = Vec::new();
    // SAFETY: plain COM calls.
    unsafe {
        let Ok(list) = e.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE) else {
            return found;
        };
        for i in 0..list.GetCount().unwrap_or(0) {
            let Ok(device) = list.Item(i) else { continue };
            let Some(id) = device_id(&device) else {
                continue;
            };
            found.push(SoundDevice {
                name: friendly_name(&device),
                default: current.as_deref() == Some(id.as_str()),
                id,
            });
        }
    }
    found.sort_by_key(|d| d.name.to_lowercase());
    found
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Mixer {
    /// Friendly name of the default output device; empty without one.
    pub output: String,
    /// Friendly name of the default microphone; empty without one.
    pub input: String,
    /// The active output / input devices.
    pub outputs: Vec<SoundDevice>,
    pub inputs: Vec<SoundDevice>,
    /// Input level of the default microphone, 0..=1.
    pub mic_level: Option<f32>,
    pub apps: Vec<AppVolume>,
}

pub(crate) enum Cmd {
    Refresh,
    SetApp(String, f32),
    MuteApp(String, bool),
    SetMic(f32),
    /// Make the device with this id the default.
    SetDefault(String),
}

/// Marks changes made by this process.
const CONTEXT: GUID = GUID::from_u128(0x2b7d4c11_53aa_4e0f_9c67_1f0a8e6d4b32);

pub(crate) fn start(out: Out) -> Sender<Cmd> {
    let (tx, rx) = channel::<Cmd>();
    std::thread::spawn(move || {
        init_com();
        // SAFETY: standard COM activation.
        let enumerator: Option<IMMDeviceEnumerator> =
            unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }.ok();
        let Some(enumerator) = enumerator else {
            return;
        };
        while let Ok(mut cmd) = rx.recv() {
            // A dragged slider sends many levels: only the newest matters.
            while matches!(cmd, Cmd::SetApp(..) | Cmd::SetMic(_)) {
                match rx.try_recv() {
                    Ok(next) => {
                        let same = matches!((&cmd, &next), (Cmd::SetMic(_), Cmd::SetMic(_)))
                            || matches!((&cmd, &next), (Cmd::SetApp(a, _), Cmd::SetApp(b, _)) if a == b);
                        if !same {
                            apply(&cmd, &enumerator, &out);
                        }
                        cmd = next;
                    }
                    Err(_) => break,
                }
            }
            apply(&cmd, &enumerator, &out);
        }
    });
    tx
}

fn apply(cmd: &Cmd, enumerator: &IMMDeviceEnumerator, out: &Out) {
    match cmd {
        Cmd::Refresh => out.send(Event::Mixer(read(enumerator))),
        Cmd::SetApp(name, level) => {
            let level = level.clamp(0.0, 1.0);
            let mut failed = false;
            for (app, volume) in sessions(enumerator) {
                if app == *name {
                    // SAFETY: level is within 0..=1; valid GUID pointer.
                    failed |= unsafe { volume.SetMasterVolume(level, &CONTEXT) }.is_err();
                }
            }
            if failed {
                out.send(Event::Mixer(read(enumerator)));
            }
        }
        Cmd::MuteApp(name, muted) => {
            for (app, volume) in sessions(enumerator) {
                if app == *name {
                    // SAFETY: valid GUID pointer.
                    unsafe {
                        let _ = volume.SetMute(*muted, &CONTEXT);
                    }
                }
            }
            out.send(Event::Mixer(read(enumerator)));
        }
        Cmd::SetDefault(id) => {
            if !set_default(id) {
                out.send(Event::SoundFailed("Could not switch device"));
            }
            out.send(Event::Mixer(read(enumerator)));
        }
        Cmd::SetMic(level) => {
            let ok = endpoint_volume(enumerator, eCapture, eCommunications).is_some_and(|v| {
                // SAFETY: level is within 0..=1; valid GUID pointer.
                unsafe { v.SetMasterVolumeLevelScalar(level.clamp(0.0, 1.0), &CONTEXT) }.is_ok()
            });
            if !ok {
                out.send(Event::Mixer(read(enumerator)));
            }
        }
    }
}

fn default_device(e: &IMMDeviceEnumerator, flow: EDataFlow, role: ERole) -> Option<IMMDevice> {
    // SAFETY: plain COM call.
    unsafe { e.GetDefaultAudioEndpoint(flow, role) }.ok()
}

fn endpoint_volume(
    e: &IMMDeviceEnumerator,
    flow: EDataFlow,
    role: ERole,
) -> Option<IAudioEndpointVolume> {
    let device = default_device(e, flow, role)?;
    // SAFETY: plain COM activation.
    unsafe { device.Activate(CLSCTX_ALL, None) }.ok()
}

/// "The friendly name of the endpoint device (for example, "Speakers (XYZ
/// Audio Adapter)")", read from its property store.
/// <https://learn.microsoft.com/windows/win32/coreaudio/device-properties>
fn friendly_name(device: &IMMDevice) -> String {
    // SAFETY: plain COM calls; the value is owned and dropped here.
    unsafe {
        device
            .OpenPropertyStore(STGM_READ)
            .and_then(|store| store.GetValue(&PKEY_Device_FriendlyName))
            .map(|value| value.to_string())
            .unwrap_or_default()
    }
}

/// Every live session on the default output device, by app name.
fn sessions(e: &IMMDeviceEnumerator) -> Vec<(String, ISimpleAudioVolume)> {
    let mut found = Vec::new();
    let Some(device) = default_device(e, eRender, eMultimedia) else {
        return found;
    };
    // SAFETY: plain COM calls on objects owned by this thread.
    unsafe {
        let Ok(manager) = device.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) else {
            return found;
        };
        let Ok(list) = manager.GetSessionEnumerator() else {
            return found;
        };
        for i in 0..list.GetCount().unwrap_or(0) {
            let Ok(control) = list.GetSession(i) else {
                continue;
            };
            if control.GetState() == Ok(AudioSessionStateExpired) {
                continue;
            }
            let Ok(control2) = control.cast::<IAudioSessionControl2>() else {
                continue;
            };
            let Ok(volume) = control.cast::<ISimpleAudioVolume>() else {
                continue;
            };
            // S_OK: "The session is a system sounds session."
            let name = if control2.IsSystemSoundsSession() == S_OK {
                "System sounds".to_owned()
            } else {
                match control2.GetProcessId() {
                    Ok(pid) if pid != 0 => process_name(pid),
                    _ => String::new(),
                }
            };
            if !name.is_empty() {
                found.push((name, volume));
            }
        }
    }
    found
}

/// A process's program name ("chrome" for chrome.exe), tidied for display.
fn process_name(pid: u32) -> String {
    let mut buffer = [0u16; 520];
    let mut len = buffer.len() as u32;
    // SAFETY: the handle is closed below; the buffer outlives the call.
    let path = unsafe {
        let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return String::new();
        };
        let ok = QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            PWSTR(buffer.as_mut_ptr()),
            &mut len,
        )
        .is_ok();
        let _ = CloseHandle(process);
        if !ok {
            return String::new();
        }
        String::from_utf16_lossy(&buffer[..len as usize])
    };
    let stem = Path::new(&path)
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    display_name(&stem)
}

/// "msedge" -> "Msedge", "my_app-x" -> "My app x": first letter raised,
/// separators to spaces.
pub(crate) fn display_name(stem: &str) -> String {
    let spaced: String = stem
        .chars()
        .map(|c| if c == '_' || c == '-' { ' ' } else { c })
        .collect();
    let mut chars = spaced.trim().chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

fn read(e: &IMMDeviceEnumerator) -> Mixer {
    let mut apps: Vec<AppVolume> = Vec::new();
    for (name, volume) in sessions(e) {
        // SAFETY: plain COM getters.
        let (level, muted) = unsafe {
            (
                volume.GetMasterVolume().unwrap_or(1.0),
                volume.GetMute().is_ok_and(|m| m.as_bool()),
            )
        };
        // An app with several sessions is one row.
        if let Some(app) = apps.iter_mut().find(|a| a.name == name) {
            app.level = app.level.max(level);
            app.muted &= muted;
        } else {
            apps.push(AppVolume { name, level, muted });
        }
    }
    apps.sort_by(|a, b| {
        (a.name == "System sounds")
            .cmp(&(b.name == "System sounds"))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    Mixer {
        output: default_device(e, eRender, eMultimedia)
            .map(|d| friendly_name(&d))
            .unwrap_or_default(),
        input: default_device(e, eCapture, eCommunications)
            .map(|d| friendly_name(&d))
            .unwrap_or_default(),
        outputs: devices(e, eRender, eMultimedia),
        inputs: devices(e, eCapture, eCommunications),
        mic_level: endpoint_volume(e, eCapture, eCommunications)
            // SAFETY: plain COM getter.
            .and_then(|v| unsafe { v.GetMasterVolumeLevelScalar() }.ok()),
        apps,
    }
}

#[cfg(test)]
mod tests {
    use super::display_name;

    #[test]
    fn program_names_are_tidied() {
        assert_eq!(display_name("chrome"), "Chrome");
        assert_eq!(display_name("my_app-x"), "My app x");
        assert_eq!(display_name(""), "");
    }
}
