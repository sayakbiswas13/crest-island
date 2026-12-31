//! What the scenes display. Plain data: this crate does not know where any
//! of it comes from.

/// Glyphs of the system icon font (Segoe Fluent Icons), the one icon set.
pub mod glyph {
    pub const WIFI: char = '\u{E701}';
    pub const BLUETOOTH: char = '\u{E702}';
    pub const BRIGHTNESS: char = '\u{E706}';
    pub const VOLUME: char = '\u{E767}';
    pub const MUTE: char = '\u{E74F}';
    pub const PLAY: char = '\u{E768}';
    pub const PAUSE: char = '\u{E769}';
    pub const PREVIOUS: char = '\u{E892}';
    pub const NEXT: char = '\u{E893}';
    pub const MUSIC: char = '\u{E8D6}';
    pub const BACK: char = '\u{E76B}';
    pub const LOCK: char = '\u{E72E}';
    pub const CHECK: char = '\u{E73E}';
    pub const MIC: char = '\u{E720}';
    pub const SETTINGS: char = '\u{E713}';
    pub const SNIP: char = '\u{E8C6}';
    pub const AWAKE: char = '\u{EA80}';
    pub const BELL: char = '\u{EA8F}';
    pub const CLOSE: char = '\u{E711}';
    /// Programs running in the background.
    pub const APPS: char = '\u{E71D}';
    // Quick settings. These ids have no font glyph behind them: every one
    // is drawn in `icons.rs`.
    pub const AIRPLANE: char = '\u{F100}';
    pub const HOTSPOT: char = '\u{F101}';
    pub const SAVER: char = '\u{F102}';
    pub const NIGHT: char = '\u{F103}';
    pub const NEARBY: char = '\u{F104}';
    pub const PROJECT: char = '\u{F105}';
    pub const CAST: char = '\u{F106}';
    pub const ACCESS: char = '\u{F107}';
    pub const CAPTIONS: char = '\u{F108}';
    pub const FOCUS: char = '\u{F109}';
    pub const DISPLAY: char = '\u{F10A}';
    pub const TIMER: char = '\u{F10B}';
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MediaView {
    pub title: String,
    pub artist: String,
    pub playing: bool,
    /// (position, length) in seconds.
    pub timeline: Option<(f64, f64)>,
    pub can_toggle: bool,
    pub can_next: bool,
    pub can_previous: bool,
    /// The app playing accepts a new position.
    pub can_seek: bool,
    /// The cover: side in pixels and its square of top-down BGRA pixels
    /// with premultiplied alpha.
    pub art: Option<(u32, std::sync::Arc<Vec<u8>>)>,
}

impl MediaView {
    /// The same without the position, which moves by itself: what the
    /// drawing of everything but the progress line depends on.
    pub fn still(&self) -> Self {
        Self {
            timeline: None,
            ..self.clone()
        }
    }

    /// One line for the grown chip: "Title — Artist".
    pub fn line(&self) -> String {
        match (self.title.is_empty(), self.artist.is_empty()) {
            (false, false) => format!("{} \u{2014} {}", self.title, self.artist),
            (false, true) => self.title.clone(),
            (true, false) => self.artist.clone(),
            (true, true) => self.short().into(),
        }
    }

    pub fn short(&self) -> &str {
        if !self.title.is_empty() {
            &self.title
        } else if self.playing {
            "Playing"
        } else if self.can_toggle {
            "Paused"
        } else {
            "Not playing"
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Toggle {
    On,
    Off,
    #[default]
    Unavailable,
}

/// A Wi-Fi network in the list.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NetworkRow {
    pub name: String,
    /// 0..=100.
    pub signal: u8,
    pub secured: bool,
    pub connected: bool,
    /// Windows already knows this network's password.
    pub known: bool,
    /// What is being done with it right now ("Connecting..."); empty if
    /// nothing.
    pub busy: &'static str,
}

/// The page that asks for a network's password.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct KeyView {
    pub name: String,
    /// 0..=100.
    pub signal: u8,
    /// How many characters have been typed.
    pub typed: usize,
    /// The characters themselves, only while the user has asked to see them.
    pub shown: Option<String>,
    /// What is typed can be a password for this network.
    pub ready: bool,
    /// The connection is being made.
    pub busy: bool,
    /// Why the last try did not work; empty if there was none.
    pub error: String,
}

/// What the Wi-Fi list shows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum NetworkList {
    /// Asked, no answer yet.
    #[default]
    Loading,
    Rows(Vec<NetworkRow>),
    /// Windows will not list networks without location access.
    NeedsLocation,
    Unavailable,
}

/// A paired Bluetooth device in the list.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DeviceRow {
    pub name: String,
    pub connected: bool,
    /// An audio device: it gets a Connect / Disconnect button.
    pub audio: bool,
    /// What is being done with it right now ("Connecting..."); empty if
    /// nothing.
    pub busy: &'static str,
}

/// The Sound page beyond the output volume.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SoundView {
    /// Names of the default output device and microphone; empty if unknown.
    pub output: String,
    pub input: String,
    /// Microphone (input level 0..=1, muted); `None` without one.
    pub mic: Option<(f32, bool)>,
    /// Apps with sound: (name, level 0..=1, muted).
    pub apps: Vec<(String, f32, bool)>,
    /// Every output device and microphone: (name, is the default).
    pub outputs: Vec<(String, bool)>,
    pub inputs: Vec<(String, bool)>,
}

/// The quick settings whose state Windows lets an app read.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct QuickView {
    /// Mobile hotspot; `Unavailable` when this PC cannot share a connection.
    pub hotspot: Toggle,
    /// Energy saver is on.
    pub saver: bool,
    /// Windows' power mode: 0 best efficiency, 1 balanced, 2 best
    /// performance; `None` when it cannot be read.
    pub power_mode: Option<usize>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ControlView {
    pub quick: QuickView,
    pub sound: SoundView,
    /// Programs running without a window.
    pub apps: Vec<AppRow>,
    /// The row whose menu is open (right click, or its "more" button).
    pub apps_armed: Option<usize>,
    /// The menu item under the pointer.
    pub apps_menu_hot: Option<usize>,
    pub wifi: Toggle,
    /// Line under "Wi-Fi": the connected network, or a state.
    pub wifi_line: String,
    pub bluetooth: Toggle,
    /// Line under "Bluetooth": the connected device, or a state.
    pub bluetooth_line: String,
    /// 0..=1; `None` when this display's brightness cannot be controlled.
    pub brightness: Option<f32>,
    /// (level 0..=1, muted); `None` without an output device.
    pub volume: Option<(f32, bool)>,
    /// What is playing, without its position (so it only changes with the
    /// track or play state).
    pub media: Option<MediaView>,
    pub networks: NetworkList,
    /// A fresh look for networks is still running.
    pub wifi_searching: bool,
    /// The rows are only the saved networks: Windows has not said which
    /// networks are in range.
    pub wifi_limited: bool,
    /// The password page.
    pub key: KeyView,
    pub devices: Vec<DeviceRow>,
    /// Microphone: `Some(muted)`, `None` without one.
    pub mic: Option<bool>,
    /// This app is keeping the PC and display awake.
    pub awake: bool,
    /// (percent, charging, on mains power); `None` without a battery.
    pub battery: Option<(Option<u8>, bool, bool)>,
    /// Seconds of battery left, when Windows has an estimate.
    pub battery_left: Option<u32>,
    /// The power button (0 sleep, 1 restart, 2 shut down) waiting for a
    /// second click.
    pub power_armed: Option<usize>,
    pub notices: NoticeList,
    /// How many notifications are scrolled off above the first row shown.
    pub notice_scroll: usize,
    pub calendar: CalendarView,
    pub timer: TimerView,
    /// The reason the last change was refused, if any.
    pub note: String,
}

/// The timer page: a countdown and a stopwatch.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TimerView {
    /// What is left, or what it is set to: "5:00".
    pub time: String,
    pub phase: island_core::timer::TimerPhase,
    /// Start has something to count.
    pub can_start: bool,
    /// The stopwatch's count: "0:00".
    pub watch: String,
    pub watch_running: bool,
    /// Nothing counted: Reset has nothing to do.
    pub watch_zero: bool,
}

impl TimerView {
    /// Everything but the two times, which move every second.
    pub fn state(&self) -> (island_core::timer::TimerPhase, bool, bool, bool) {
        (
            self.phase,
            self.can_start,
            self.watch_running,
            self.watch_zero,
        )
    }
}

/// The calendar drop-down: a month, and today.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CalendarView {
    /// The month on show.
    pub year: i32,
    pub month: u32,
    /// "December 2026".
    pub title: String,
    /// Today as (year, month, day), its weekday name and date in words.
    pub today: (i32, u32, u32),
    pub weekday: String,
    pub date: String,
    pub time: String,
    /// First day of the week, 0 = Monday, and the seven column labels.
    pub first_day: u32,
    pub day_names: [String; 7],
}

/// A notification in the list.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NoticeRow {
    pub app: String,
    pub title: String,
    pub body: String,
    /// "now", "5m", "2h", "3d".
    pub age: String,
    /// The app's logo, as an encoded image.
    pub icon: Option<IconImage>,
}

/// A program running in the background, on its list page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppRow {
    pub name: String,
    pub icon: Option<IconImage>,
}

/// An app icon to draw.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IconImage {
    /// An encoded image (PNG and the like).
    Encoded(std::sync::Arc<Vec<u8>>),
    /// Width, height and top-down BGRA pixels with premultiplied alpha.
    Pixels(u32, u32, std::sync::Arc<Vec<u8>>),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum NoticeList {
    #[default]
    Loading,
    /// Newest first, with the total (the list may be cut short).
    Rows(Vec<NoticeRow>, usize),
    NoAccess,
    Unavailable,
}

/// How long ago, in a few characters.
pub fn age(seconds: i64) -> String {
    match seconds {
        i64::MIN..=59 => "now".into(),
        60..=3599 => format!("{}m", seconds / 60),
        3600..=86_399 => format!("{}h", seconds / 3600),
        _ => format!("{}d", seconds / 86_400),
    }
}

/// m:ss, or h:mm:ss from one hour.
pub fn clock_time(seconds: f64) -> String {
    let s = seconds.max(0.0).round() as u64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_times() {
        assert_eq!(clock_time(0.0), "0:00");
        assert_eq!(clock_time(67.4), "1:07");
        assert_eq!(clock_time(3725.0), "1:02:05");
    }

    #[test]
    fn media_line_handles_missing_parts() {
        let mut m = MediaView::default();
        // With no title, say what the player is doing.
        assert_eq!(m.line(), "Not playing");
        m.can_toggle = true;
        assert_eq!(m.short(), "Paused");
        m.playing = true;
        assert_eq!(m.line(), "Playing");
        m.title = "A".into();
        assert_eq!((m.line().as_str(), m.short()), ("A", "A"));
        m.artist = "B".into();
        assert_eq!(m.line(), "A \u{2014} B");
    }
}
