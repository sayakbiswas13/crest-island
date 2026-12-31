//! Windows integrations for Crest Island: volume, battery, radios, display
//! brightness and the system media session.
//!
//! Rules every module here follows:
//! - Each integration runs on its own background thread. The caller (the UI
//!   thread) only sends commands and drains [`Event`]s; it never waits.
//! - Waits on other processes or services have a timeout.
//! - Changes arrive as system events, not by polling.
//! - A failing integration reports "unavailable" for itself and nothing else.
//! - Nothing read here (media titles included) is logged or written to disk.

mod apps;
mod audio;
mod brightness;
mod btaudio;
mod devices;
mod media;
mod mic;
mod mixer;
mod notifications;
mod power;
mod quick;
mod radios;
mod wait;
mod wifi;

use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;

pub use apps::BackgroundApp;
pub use audio::VolumeState;
pub use devices::{probe_audio, Device};
pub use media::{Art, MediaAction, MediaState};
pub use mixer::{sound_switch_check, AppVolume, Mixer, SoundDevice};
pub use notifications::{official_change_event, Icon, Notice, Notices};
pub use power::Battery;
pub use quick::{power_mode_check, sleep_now, system_program, QuickState};
pub use radios::{RadioKind, RadioState};
pub use wifi::{probe as probe_wifi, Lock, Network, Networks};

/// Called from a background thread after an [`Event`] has been queued, to
/// wake the consumer. Must not block.
pub type Wake = Arc<dyn Fn() + Send + Sync>;

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// Default output device volume; `None` when there is no output device.
    Volume(Option<VolumeState>),
    Battery(Battery),
    Radio(RadioKind, RadioState),
    /// A requested radio change was refused; the control should revert.
    RadioFailed(RadioKind, &'static str),
    /// Internal display brightness in percent; `None` when it cannot be
    /// controlled (desktop monitors, or the query failed).
    Brightness(Option<u8>),
    BrightnessFailed(&'static str),
    /// The session Windows considers current; `None` when nothing is playing.
    Media(Option<MediaState>),
    MediaFailed(&'static str),
    /// Name of the connected Wi-Fi network; `None` when not on Wi-Fi.
    WifiName(Option<String>),
    /// Networks in range, after [`System::scan_wifi`].
    Networks(Networks),
    /// A fresh look for networks has started (true) or ended (false); the
    /// list sent before it is what Windows already knew.
    WifiScanning(bool),
    WifiFailed(&'static str),
    /// The rows of [`Event::Networks`] are only the saved networks (true):
    /// Windows is keeping back which networks are in range until this app
    /// may use location.
    WifiLimited(bool),
    /// A connection this app asked for has been made.
    WifiJoined,
    /// Paired Bluetooth devices, connected ones first.
    Devices(Vec<Device>),
    /// A device could not be asked to connect or disconnect.
    DeviceFailed(&'static str),
    /// The default microphone: `Some(muted)`, `None` without one.
    Mic(Option<bool>),
    /// Default devices, microphone level and per-app volumes, after
    /// [`System::refresh_mixer`].
    Mixer(Mixer),
    /// Programs running without a window, after [`System::refresh_apps`].
    Apps(Vec<BackgroundApp>),
    /// An action on one of them failed, with a short reason.
    AppsFailed(&'static str),
    /// A sound change was refused.
    SoundFailed(&'static str),
    /// Hotspot and energy saver, at start and after [`System::refresh_quick`].
    Quick(QuickState),
    /// The hotspot could not be switched.
    QuickFailed(&'static str),
    /// The user's notifications. Never log or store what is inside.
    Notices(Notices),
}

#[derive(Clone)]
pub(crate) struct Out {
    tx: Sender<Event>,
    wake: Wake,
}

impl Out {
    pub(crate) fn send(&self, e: Event) {
        if self.tx.send(e).is_ok() {
            (self.wake)();
        }
    }
}

/// Handle to every integration. Dropping it stops sending commands; the
/// threads end with the process.
pub struct System {
    events: Receiver<Event>,
    audio: Sender<audio::Cmd>,
    radios: Sender<radios::Cmd>,
    brightness: Sender<u8>,
    media: Sender<media::Cmd>,
    power: Sender<()>,
    wifi: Sender<wifi::Cmd>,
    notices: Sender<notifications::Cmd>,
    mic: Sender<mic::Cmd>,
    mixer: Sender<mixer::Cmd>,
    apps: Sender<apps::Cmd>,
    quick: Sender<quick::Cmd>,
    /// For commands that run on a thread of their own.
    out: Out,
}

impl System {
    /// Start every integration. Returns at once; first states arrive as events.
    pub fn start(wake: Wake) -> Self {
        let (tx, events) = channel();
        let out = Out { tx, wake };
        Self {
            events,
            audio: audio::start(out.clone()),
            radios: radios::start(out.clone()),
            brightness: brightness::start(out.clone()),
            media: media::start(out.clone()),
            wifi: wifi::start(out.clone()),
            notices: notifications::start(out.clone()),
            mic: mic::start(out.clone()),
            mixer: mixer::start(out.clone()),
            apps: apps::start(out.clone()),
            quick: quick::start(out.clone()),
            power: {
                devices::start(out.clone());
                power::start(out.clone())
            },
            out,
        }
    }

    /// Ask a paired Bluetooth audio device to connect or disconnect. The
    /// list of devices says what became of it.
    pub fn switch_device(&self, device: &Device, connect: bool) {
        devices::switch(
            self.out.clone(),
            device.container.clone(),
            device.name.clone(),
            connect,
        );
    }

    /// The next queued event, if any. Never blocks.
    pub fn poll(&self) -> Option<Event> {
        self.events.try_recv().ok()
    }

    /// Volume as a fraction 0..=1 of the default output device.
    pub fn set_volume(&self, level: f32) {
        let _ = self.audio.send(audio::Cmd::SetLevel(level.clamp(0.0, 1.0)));
    }

    pub fn set_muted(&self, muted: bool) {
        let _ = self.audio.send(audio::Cmd::SetMute(muted));
    }

    pub fn set_radio(&self, kind: RadioKind, on: bool) {
        let _ = self.radios.send(radios::Cmd::Set(kind, on));
    }

    /// Internal display brightness in percent.
    pub fn set_brightness(&self, percent: u8) {
        let _ = self.brightness.send(percent.min(100));
    }

    pub fn media(&self, action: MediaAction) {
        let _ = self.media.send(media::Cmd::Do(action));
    }

    /// Look for Wi-Fi networks and report them as [`Event::Networks`]. On
    /// first use Windows may ask the user for location access.
    pub fn scan_wifi(&self) {
        let _ = self.wifi.send(wifi::Cmd::Scan);
    }

    /// Join a network Windows has a saved profile for.
    pub fn connect_wifi(&self, profile: &str) {
        let _ = self.wifi.send(wifi::Cmd::Connect(profile.to_string()));
    }

    /// Join a network Windows has no saved profile for, with the password
    /// if it wants one. The password is handed to Windows and not kept.
    pub fn join_wifi(&self, network: &Network, key: Option<String>) {
        let _ = self.wifi.send(wifi::Cmd::Join {
            name: network.name.clone(),
            ssid: network.ssid.clone(),
            lock: network.lock,
            key,
        });
    }

    /// Leave the Wi-Fi network this PC is on.
    pub fn disconnect_wifi(&self) {
        let _ = self.wifi.send(wifi::Cmd::Disconnect);
    }

    /// List the programs running in the background; arrives as [`Event::Apps`].
    pub fn refresh_apps(&self) {
        let _ = self.apps.send(apps::Cmd::Refresh);
    }

    /// Ask the windows of the program at `path` to close, then list again.
    pub fn quit_app(&self, path: &str) {
        let _ = self.apps.send(apps::Cmd::Quit(path.to_owned()));
    }

    /// End every process of the program at `path`, then list again.
    pub fn end_app(&self, path: &str) {
        let _ = self.apps.send(apps::Cmd::End(path.to_owned()));
    }

    /// Read the sound mixer again; it arrives as [`Event::Mixer`].
    pub fn refresh_mixer(&self) {
        let _ = self.mixer.send(mixer::Cmd::Refresh);
    }

    /// Volume (0..=1) of one app, by the name the mixer gave it.
    pub fn set_app_volume(&self, name: &str, level: f32) {
        let _ = self.mixer.send(mixer::Cmd::SetApp(name.to_owned(), level));
    }

    pub fn set_app_muted(&self, name: &str, muted: bool) {
        let _ = self.mixer.send(mixer::Cmd::MuteApp(name.to_owned(), muted));
    }

    /// Make a sound device (by its id from [`Mixer`]) the default for its
    /// direction. Unofficial: see `mixer.rs`.
    pub fn set_default_sound_device(&self, id: &str) {
        let _ = self.mixer.send(mixer::Cmd::SetDefault(id.to_owned()));
    }

    /// Input level (0..=1) of the default microphone.
    pub fn set_mic_level(&self, level: f32) {
        let _ = self.mixer.send(mixer::Cmd::SetMic(level));
    }

    /// Mute or unmute the default microphone.
    pub fn set_mic_mute(&self, muted: bool) {
        let _ = self.mic.send(mic::Cmd::SetMute(muted));
    }

    /// Read the notifications again (they are also re-read on their own
    /// when Windows shows or removes one).
    pub fn refresh_notices(&self) {
        let _ = self.notices.send(notifications::Cmd::Refresh);
    }

    /// Remove one notification, for the user, everywhere in Windows.
    pub fn dismiss_notice(&self, id: u32) {
        let _ = self.notices.send(notifications::Cmd::Dismiss(id));
    }

    /// Remove every notification. Only on the user's explicit request.
    pub fn clear_notices(&self) {
        let _ = self.notices.send(notifications::Cmd::ClearAll);
    }

    /// Read the hotspot and energy saver again; arrives as [`Event::Quick`].
    pub fn refresh_quick(&self) {
        let _ = self.quick.send(quick::Cmd::Refresh);
    }

    /// Windows' power mode (0 efficiency, 1 balanced, 2 performance), then
    /// read it back. Unofficial: see `quick.rs`.
    pub fn set_power_mode(&self, mode: u8) {
        let _ = self.quick.send(quick::Cmd::PowerMode(mode));
    }

    /// Switch the mobile hotspot, then read it back.
    pub fn set_hotspot(&self, on: bool) {
        let _ = self.quick.send(quick::Cmd::Hotspot(on));
    }

    /// Re-read the battery alone; reported only if it changed.
    pub fn reread_battery(&self) {
        let _ = self.power.send(());
    }

    /// Re-read the battery and energy saver (call on `WM_POWERBROADCAST`).
    pub fn refresh_battery(&self) {
        let _ = self.quick.send(quick::Cmd::Refresh);
        let _ = self.power.send(());
    }
}
