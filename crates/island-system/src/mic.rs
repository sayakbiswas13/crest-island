//! Mute state of the default microphone, with change notifications.
//! <https://learn.microsoft.com/windows/win32/api/mmdeviceapi/nf-mmdeviceapi-immdeviceenumerator-getdefaultaudioendpoint>
//! ("The data-flow direction for a capture device is eCapture"; with no
//! device the call fails, which is reported here as `None`.)

use std::sync::mpsc::{channel, Sender};
use std::sync::Mutex;

use windows::core::{implement, Result, GUID, PCWSTR};
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::Media::Audio::Endpoints::{
    IAudioEndpointVolume, IAudioEndpointVolumeCallback, IAudioEndpointVolumeCallback_Impl,
};
use windows::Win32::Media::Audio::{
    eCapture, eCommunications, EDataFlow, ERole, IMMDeviceEnumerator, IMMNotificationClient,
    IMMNotificationClient_Impl, MMDeviceEnumerator, AUDIO_VOLUME_NOTIFICATION_DATA, DEVICE_STATE,
};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};

use crate::wait::init_com;
use crate::{Event, Out};

pub(crate) enum Cmd {
    SetMute(bool),
    /// The default microphone may have changed.
    Rebind,
}

const CONTEXT: GUID = GUID::from_u128(0x2b8d7c41_55aa_4e0f_9c63_7a1e0d4b6f22);

#[implement(IAudioEndpointVolumeCallback)]
struct MuteCallback {
    out: Mutex<Out>,
}

impl IAudioEndpointVolumeCallback_Impl for MuteCallback_Impl {
    fn OnNotify(&self, data: *mut AUDIO_VOLUME_NOTIFICATION_DATA) -> Result<()> {
        if data.is_null() {
            return Ok(());
        }
        // SAFETY: the system passes a valid structure for the duration of the call.
        let muted = unsafe { (*data).bMuted.as_bool() };
        if let Ok(out) = self.out.lock() {
            out.send(Event::Mic(Some(muted)));
        }
        Ok(())
    }
}

/// Only queues a rebind: these callbacks must not block.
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
        if flow == eCapture {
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
            .GetDefaultAudioEndpoint(eCapture, eCommunications)
            .ok()?;
        let volume: IAudioEndpointVolume = device.Activate(CLSCTX_ALL, None).ok()?;
        let callback: IAudioEndpointVolumeCallback = MuteCallback {
            out: Mutex::new(out.clone()),
        }
        .into();
        volume.RegisterControlChangeNotify(&callback).ok()?;
        Some(Bound { volume, callback })
    }
}

fn read(b: &Bound) -> Option<bool> {
    // SAFETY: plain COM getter.
    unsafe { b.volume.GetMute().ok().map(|m| m.as_bool()) }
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
            out.send(Event::Mic(None));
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
        out.send(Event::Mic(bound.as_ref().and_then(read)));
        while let Ok(cmd) = rx.recv() {
            match cmd {
                Cmd::Rebind => {
                    // Unregister from the old device before binding the new one.
                    drop(bound.take());
                    bound = bind(&enumerator, &out);
                    out.send(Event::Mic(bound.as_ref().and_then(read)));
                }
                Cmd::SetMute(muted) => {
                    if let Some(b) = &bound {
                        // SAFETY: valid GUID pointer.
                        let ok = unsafe { b.volume.SetMute(muted, &CONTEXT) }.is_ok();
                        if !ok {
                            out.send(Event::Mic(read(b)));
                        }
                    }
                }
            }
        }
    });
    tx
}
