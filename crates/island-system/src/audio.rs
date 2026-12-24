//! Volume and mute of the default output device, with change notifications.
//! <https://learn.microsoft.com/windows/win32/api/endpointvolume/nn-endpointvolume-iaudioendpointvolume>
//! <https://learn.microsoft.com/windows/win32/api/mmdeviceapi/nn-mmdeviceapi-immnotificationclient>

use std::sync::mpsc::{channel, Sender};
use std::sync::Mutex;

use windows::core::{implement, Result, GUID, PCWSTR};
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::Media::Audio::Endpoints::{
    IAudioEndpointVolume, IAudioEndpointVolumeCallback, IAudioEndpointVolumeCallback_Impl,
};
use windows::Win32::Media::Audio::{
    eMultimedia, eRender, EDataFlow, ERole, IMMDeviceEnumerator, IMMNotificationClient,
    IMMNotificationClient_Impl, MMDeviceEnumerator, AUDIO_VOLUME_NOTIFICATION_DATA, DEVICE_STATE,
};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};

use crate::wait::init_com;
use crate::{Event, Out};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VolumeState {
    /// 0..=1 on Windows' own (tapered) volume scale.
    pub level: f32,
    pub muted: bool,
    /// The change was made by this app (so a slider being dragged need not
    /// be moved again).
    pub own: bool,
}

pub(crate) enum Cmd {
    SetLevel(f32),
    SetMute(bool),
    /// The default device may have changed.
    Rebind,
}

/// Marks changes made by this process in volume notifications.
const CONTEXT: GUID = GUID::from_u128(0x6f1c2a53_9d0e_4b7a_a1c4_3b5e7d2f9a10);

#[implement(IAudioEndpointVolumeCallback)]
struct VolumeCallback {
    out: Mutex<Out>,
}

impl IAudioEndpointVolumeCallback_Impl for VolumeCallback_Impl {
    fn OnNotify(&self, data: *mut AUDIO_VOLUME_NOTIFICATION_DATA) -> Result<()> {
        if data.is_null() {
            return Ok(());
        }
        // SAFETY: the system passes a valid structure for the duration of the call.
        let d = unsafe { &*data };
        let state = VolumeState {
            level: d.fMasterVolume,
            muted: d.bMuted.as_bool(),
            own: d.guidEventContext == CONTEXT,
        };
        // Non-blocking: queue and return.
        if let Ok(out) = self.out.lock() {
            out.send(Event::Volume(Some(state)));
        }
        Ok(())
    }
}

/// Device notifications only queue a rebind; the docs require these
/// callbacks to be non-blocking and not to release device objects.
#[implement(IMMNotificationClient)]
struct DeviceWatcher {
    tx: Mutex<Sender<Cmd>>,
}

impl DeviceWatcher_Impl {
    fn rebind(&self) {
        if let Ok(tx) = self.tx.lock() {
            let _ = tx.send(Cmd::Rebind);
        }
    }
}

impl IMMNotificationClient_Impl for DeviceWatcher_Impl {
    fn OnDeviceStateChanged(&self, _id: &PCWSTR, _state: DEVICE_STATE) -> Result<()> {
        self.rebind();
        Ok(())
    }
    fn OnDeviceAdded(&self, _id: &PCWSTR) -> Result<()> {
        Ok(())
    }
    fn OnDeviceRemoved(&self, _id: &PCWSTR) -> Result<()> {
        self.rebind();
        Ok(())
    }
    fn OnDefaultDeviceChanged(&self, flow: EDataFlow, _role: ERole, _id: &PCWSTR) -> Result<()> {
        if flow == eRender {
            self.rebind();
        }
        Ok(())
    }
    fn OnPropertyValueChanged(&self, _id: &PCWSTR, _key: &PROPERTYKEY) -> Result<()> {
        Ok(())
    }
}

struct Bound {
    volume: IAudioEndpointVolume,
    callback: IAudioEndpointVolumeCallback,
}

impl Drop for Bound {
    fn drop(&mut self) {
        // "Before the client releases its final reference to the
        // IAudioEndpointVolumeCallback interface, it should call
        // UnregisterControlChangeNotify."
        // SAFETY: the same pointer that was registered.
        unsafe {
            let _ = self.volume.UnregisterControlChangeNotify(&self.callback);
        }
    }
}

fn bind(enumerator: &IMMDeviceEnumerator, out: &Out) -> Option<Bound> {
    // SAFETY: plain COM calls on objects owned by this thread.
    unsafe {
        let device = enumerator
            .GetDefaultAudioEndpoint(eRender, eMultimedia)
            .ok()?;
        let volume: IAudioEndpointVolume = device.Activate(CLSCTX_ALL, None).ok()?;
        let callback: IAudioEndpointVolumeCallback = VolumeCallback {
            out: Mutex::new(out.clone()),
        }
        .into();
        volume.RegisterControlChangeNotify(&callback).ok()?;
        Some(Bound { volume, callback })
    }
}

fn read(b: &Bound) -> Option<VolumeState> {
    // SAFETY: plain COM getters.
    unsafe {
        Some(VolumeState {
            level: b.volume.GetMasterVolumeLevelScalar().ok()?,
            muted: b.volume.GetMute().ok()?.as_bool(),
            own: false,
        })
    }
}

pub(crate) fn start(out: Out) -> Sender<Cmd> {
    let (tx, rx) = channel::<Cmd>();
    let watcher_tx = tx.clone();
    std::thread::spawn(move || {
        init_com();
        // SAFETY: standard COM activation.
        let enumerator: Option<IMMDeviceEnumerator> =
            unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }.ok();
        let Some(enumerator) = enumerator else {
            out.send(Event::Volume(None));
            return;
        };
        let watcher: IMMNotificationClient = DeviceWatcher {
            tx: Mutex::new(watcher_tx),
        }
        .into();
        // SAFETY: the watcher lives as long as this thread, which is the process.
        unsafe {
            let _ = enumerator.RegisterEndpointNotificationCallback(&watcher);
        }
        let mut bound = bind(&enumerator, &out);
        out.send(Event::Volume(bound.as_ref().and_then(read)));
        while let Ok(mut cmd) = rx.recv() {
            // A dragged slider sends many levels: only the newest matters.
            while let Cmd::SetLevel(_) = cmd {
                match rx.try_recv() {
                    Ok(next @ Cmd::SetLevel(_)) => cmd = next,
                    Ok(other) => {
                        apply(&cmd, &mut bound, &enumerator, &out);
                        cmd = other;
                    }
                    Err(_) => break,
                }
            }
            apply(&cmd, &mut bound, &enumerator, &out);
        }
    });
    tx
}

fn apply(cmd: &Cmd, bound: &mut Option<Bound>, enumerator: &IMMDeviceEnumerator, out: &Out) {
    match cmd {
        Cmd::Rebind => {
            *bound = None;
            *bound = bind(enumerator, out);
            out.send(Event::Volume(bound.as_ref().and_then(read)));
        }
        Cmd::SetLevel(level) => {
            if let Some(b) = bound {
                // SAFETY: level is clamped to 0..=1 by the caller; valid GUID pointer.
                let ok = unsafe { b.volume.SetMasterVolumeLevelScalar(*level, &CONTEXT) }.is_ok();
                if !ok {
                    out.send(Event::Volume(read(b)));
                }
            }
        }
        Cmd::SetMute(muted) => {
            if let Some(b) = bound {
                // SAFETY: valid GUID pointer.
                let ok = unsafe { b.volume.SetMute(*muted, &CONTEXT) }.is_ok();
                if !ok {
                    out.send(Event::Volume(read(b)));
                }
            }
        }
    }
}
