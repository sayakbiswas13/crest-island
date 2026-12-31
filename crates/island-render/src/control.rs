//! The control center. It lives in its own window at the right end of the
//! bar; the shape grows down and to the left from under its button, inside
//! a window that never resizes.
//!
//! Main page: Wi-Fi and Bluetooth tiles (the round icon switches the radio,
//! the name opens its list), a media tile, a grid of quick settings, and
//! Display and Sound sliders. A quick setting that Windows gives apps no way
//! to switch opens Windows' own page for it.
//! The Wi-Fi and Bluetooth pages replace it with a list.
//!
//! ```text
//! root (scaled to the monitor DPI)
//! └─ fade (reduced-motion fade)
//!    └─ panel (opacity follows the first few DIPs of height)
//!       ├─ body with soft shadow, inner edge highlight
//!       └─ content, clipped to the body
//!          ├─ main page: tiles, media, sliders
//!          └─ list page
//! ```

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use island_core::layout::control as K;
use island_core::Tuning;
use windows::core::{Interface, Result};
use windows::UI::Color;
use windows::UI::Composition::{
    CompositionRoundedRectangleGeometry, Compositor, ContainerVisual, SpriteVisual, Visual,
};
use windows_numerics::Vector3;

use crate::anim::{h, tween_scalar, tween_vec2, tween_vec3, tween_vec3_curve, uniform_scale};
pub use crate::content::QuickView;
use crate::content::{glyph, ControlView, IconImage, NetworkList, NoticeList, Toggle};
use crate::gfx::{Gfx, Painter, Seg, TextStyle};
use crate::motion::Motion;
use crate::surface::{blink, co, color, v2, v3, Group, Layers};
use crate::theme::Theme;

// Layout, in DIPs from the open shape's top-left corner.
const PAD: f32 = 14.0;
const GAP: f32 = 12.0;
const COL: f32 = (K::OPEN_WIDTH - PAD * 2.0 - GAP) * 0.5;
const RIGHT_X: f32 = PAD + COL + GAP;
const TILE_H: f32 = 64.0;
const ROW_Y: [f32; 2] = [PAD, PAD + (TILE_H + GAP)];
/// The round quick settings: six across, under the pill tiles.
const GRID_Y: f32 = PAD + (TILE_H + GAP) * 4.0;
const ROUND: f32 = 46.0;
const ROUND_GAP: f32 = 10.0;
const ROUND_PITCH: f32 = (K::OPEN_WIDTH - PAD * 2.0 - ROUND) / 5.0;
const GRID_H: f32 = ROUND * 2.0 + ROUND_GAP;
/// Left part of a radio tile that switches it; the rest opens its list.
const ICON_ZONE: f32 = 60.0;
const MEDIA_H: f32 = TILE_H * 2.0 + GAP;
const MEDIA_BUTTON_Y: f32 = 116.0;
/// The cover picture, at the tile's top left.
const ART: f32 = 36.0;
const ART_AT: (f32, f32) = (14.0, 12.0);
/// The progress line of the media tile: left edge, centre line and width,
/// inside the tile.
const SEEK_X: f32 = 14.0;
const SEEK_Y: f32 = 93.0;
const SEEK_W: f32 = COL - 28.0;
/// Height of the progress line's own layer (the line is in its middle).
const SEEK_H: f32 = 12.0;
const MEDIA_BUTTON_DX: f32 = 44.0;
const MEDIA_BUTTON: f32 = 36.0;
const CARD_W: f32 = K::OPEN_WIDTH - PAD * 2.0;
const CARD_H: f32 = 62.0;
const CARD_Y: [f32; 2] = [GRID_Y + GRID_H + GAP, GRID_Y + GRID_H + GAP + CARD_H + GAP];
const TRACK_X: f32 = PAD + 44.0;
const TRACK_W: f32 = CARD_W - 88.0;
const TRACK_DY: f32 = 38.0;
const TRACK_H: f32 = 6.0;
// List pages.
const HEADER_H: f32 = 56.0;
const ROW_H: f32 = 36.0;
/// Rows that fit between the header and the footer.
pub const MAX_ROWS: usize = 13;
const NOTICE_H: f32 = 72.0;
const NOTICE_ICON: f32 = 36.0;
/// The "Clear all" pill: x, y, width, height.
const CLEAR: (f32, f32, f32, f32) = (K::OPEN_WIDTH - 20.0 - 78.0, 14.0, 78.0, 28.0);
/// Notifications that fit.
pub const MAX_NOTICES: usize = 6;
const FOOTER_Y: f32 = HEADER_H + ROW_H * MAX_ROWS as f32;
const FOOTER_H: f32 = 40.0;
/// Password page: the field (x, y, width, height), the width of its
/// "Show" word, and the two buttons under it.
const KEY_FIELD: (f32, f32, f32, f32) = (PAD, HEADER_H + 62.0, K::OPEN_WIDTH - PAD * 2.0, 40.0);
const KEY_SHOW_W: f32 = 56.0;
const KEY_BTN_Y: f32 = KEY_FIELD.1 + KEY_FIELD.3 + 38.0;
const KEY_BTN_H: f32 = 34.0;
const KEY_BTN_W: f32 = (K::OPEN_WIDTH - PAD * 2.0 - 8.0) / 2.0;
/// The "Disconnect" pill on the connected network: (left, width, height).
const DISCONNECT: (f32, f32, f32) = (K::OPEN_WIDTH - PAD - 92.0, 86.0, 24.0);
// Sound and battery pages.
const BIG_Y: f32 = 70.0;
// Sound page: a caption and a slider for the output, the same for the
// microphone, then a row per app.
const OUT_CAP_Y: f32 = 62.0;
const SOUND_TRACK_Y: f32 = 96.0;
const MIC_CAP_Y: f32 = 124.0;
const MIC_TRACK_Y: f32 = 158.0;
const APPS_CAP_Y: f32 = 186.0;
const APP_Y0: f32 = 208.0;
const APP_H: f32 = 40.0;
/// App rows that fit.
pub const MAX_APPS: usize = 7;
const APP_NAME_W: f32 = 128.0;
const APP_TRACK_X: f32 = PAD + 140.0;
const APP_TRACK_W: f32 = 148.0;
/// The icon at the left of a slider, which mutes: (x, width).
const KNOB_ICON: (f32, f32) = (PAD, 38.0);
const _: () = assert!(APP_Y0 + APP_H * MAX_APPS as f32 <= FOOTER_Y);
const BATTERY_BAR_Y: f32 = 142.0;
// Battery page: power mode, two rows, and the power buttons.
const MODE_CAP_Y: f32 = 178.0;
const MODE_Y: f32 = 202.0;
const SEG_H: f32 = 38.0;
const SEG_GAP: f32 = 6.0;
const SEG_W: f32 = (K::OPEN_WIDTH - PAD * 2.0 - SEG_GAP * 2.0) / 3.0;
const BATTERY_ROW_Y: [f32; 2] = [262.0, 314.0];
const BATTERY_ROW_H: f32 = 44.0;
const POWER_CAP_Y: f32 = 382.0;
const POWER_Y: f32 = 406.0;
pub const POWER_MODES: [&str; 3] = ["Efficiency", "Balanced", "Performance"];
pub const POWER_ACTIONS: [&str; 3] = ["Sleep", "Restart", "Shut down"];
const _: () = assert!(POWER_Y + SEG_H + 8.0 <= FOOTER_Y);
/// The name shown over a round tile under the pointer.
const TIP: (f32, f32) = (132.0, 24.0);
// Calendar page.
/// Calendar page: the pill at the footer's right that opens the timer page
/// (x, y, width, height).
const TIMER_PILL: (f32, f32, f32, f32) = (K::OPEN_WIDTH - PAD - 92.0, FOOTER_Y + 5.0, 92.0, 30.0);
/// Timer page: the band of the large time, the two rows of buttons, then
/// the stopwatch's caption, band and buttons.
const TIMER_BAND_Y: f32 = HEADER_H + 8.0;
const TIMER_BAND_H: f32 = 70.0;
const TIMER_KEYS_Y: [f32; 2] = [164.0, 164.0 + SEG_H + 8.0];
const WATCH_CAP_Y: f32 = 276.0;
const WATCH_BAND_Y: f32 = 296.0;
const WATCH_KEYS_Y: f32 = 380.0;
const WATCH_KEY_W: f32 = (K::OPEN_WIDTH - PAD * 2.0 - SEG_GAP) / 2.0;
/// The minutes the first row of timer buttons adds.
pub const TIMER_ADDS: [u32; 3] = [1, 5, 15];
const CAL_TOP_H: f32 = 84.0;
const CAL_MONTH_Y: f32 = 92.0;
const CAL_NAV: f32 = 32.0;
const CAL_NAV_X: [f32; 2] = [K::OPEN_WIDTH - PAD - 70.0, K::OPEN_WIDTH - PAD - 34.0];
const CAL_NAMES_Y: f32 = 134.0;
const CAL_GRID_Y: f32 = 156.0;
const CAL_CELL_W: f32 = (K::OPEN_WIDTH - PAD * 2.0) / 7.0;
const CAL_CELL_H: f32 = 56.0;
const SWITCH_W: f32 = 40.0;
const SWITCH_X: f32 = K::OPEN_WIDTH - PAD - 6.0 - SWITCH_W;

const _: () = assert!(CARD_Y[1] + CARD_H + PAD <= K::OPEN_HEIGHT);
const _: () = assert!(FOOTER_Y + FOOTER_H <= K::OPEN_HEIGHT);
const _: () = assert!(CAL_GRID_Y + CAL_CELL_H * 6.0 <= FOOTER_Y);
const _: () = assert!(HEADER_H + NOTICE_H * MAX_NOTICES as f32 <= FOOTER_Y);

/// The tiles of the main page, in press-feedback order: the two radio
/// tiles, the other pill tiles, then the round ones.
const WIFI: usize = 0;
const BLUETOOTH: usize = 1;
const TILES: usize = 2 + PILLS.len() + ROUNDS.len();

/// A quick setting in the grid that is not one of the older controls.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Quick {
    Airplane,
    Hotspot,
    Saver,
    NightLight,
    Nearby,
    Project,
    Cast,
    Access,
    Captions,
    Focus,
    Display,
}

/// The settings that have a state of their own get a pill, like the radios:
/// left and right of rows three and four.
const PILLS: [ControlHit; 4] = [
    ControlHit::Quick(Quick::Hotspot),
    ControlHit::Mic,
    ControlHit::Awake,
    ControlHit::Quick(Quick::Saver),
];

/// The round ones, row by row.
const ROUNDS: [ControlHit; 12] = [
    ControlHit::Quick(Quick::Airplane),
    ControlHit::Quick(Quick::NightLight),
    ControlHit::Quick(Quick::Focus),
    ControlHit::Quick(Quick::Nearby),
    ControlHit::Quick(Quick::Project),
    ControlHit::Quick(Quick::Cast),
    ControlHit::Quick(Quick::Access),
    ControlHit::Quick(Quick::Captions),
    ControlHit::Quick(Quick::Display),
    ControlHit::Snip,
    ControlHit::Lock,
    ControlHit::Settings,
];

/// What a round tile is called, for the name shown while it is hovered.
fn round_name(hit: ControlHit) -> Option<&'static str> {
    Some(match hit {
        ControlHit::Snip => "Screen snip",
        ControlHit::Lock => "Lock",
        ControlHit::Settings => "Settings",
        ControlHit::Quick(q) => match q {
            Quick::Airplane => "Airplane mode",
            Quick::NightLight => "Night light",
            Quick::Focus => "Focus",
            Quick::Nearby => "Nearby sharing",
            Quick::Project => "Project",
            Quick::Cast => "Cast",
            Quick::Access => "Accessibility",
            Quick::Captions => "Live captions",
            Quick::Display => "Display settings",
            Quick::Hotspot | Quick::Saver => return None,
        },
        _ => return None,
    })
}

/// The control a tile stands for (not the radio tiles, which have two).
fn tile_hit(i: usize) -> ControlHit {
    if i < 2 + PILLS.len() {
        PILLS[i - 2]
    } else {
        ROUNDS[i - 2 - PILLS.len()]
    }
}

/// (x, y, width, height) of a tile.
fn slot(i: usize) -> (f32, f32, f32, f32) {
    if i < 2 {
        return (PAD, ROW_Y[i], COL, TILE_H);
    }
    if i < 2 + PILLS.len() {
        let k = i - 2;
        let x = if k.is_multiple_of(2) { PAD } else { RIGHT_X };
        let y = PAD + (TILE_H + GAP) * (2 + k / 2) as f32;
        return (x, y, COL, TILE_H);
    }
    let k = i - 2 - PILLS.len();
    (
        PAD + (k % 6) as f32 * ROUND_PITCH,
        GRID_Y + (k / 6) as f32 * (ROUND + ROUND_GAP),
        ROUND,
        ROUND,
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slider {
    Brightness,
    Volume,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Page {
    #[default]
    Main,
    Wifi,
    /// Wi-Fi: type the password of a network joined for the first time.
    WifiKey,
    Bluetooth,
    Notifications,
    Calendar,
    Sound,
    Battery,
    /// Sound: choose the output device / the microphone.
    Output,
    Input,
    /// Programs running in the background.
    Apps,
    /// A countdown timer and a stopwatch (reached from the calendar).
    Timer,
}

/// What a point in the open control center lands on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ControlHit {
    /// The round icon of a tile: switch the radio.
    WifiToggle,
    BluetoothToggle,
    /// The name part of a tile: open its list.
    WifiList,
    BluetoothList,
    /// Mute / unmute the microphone.
    Mic,
    /// Keep the PC awake, or stop doing so.
    Awake,
    Lock,
    /// Start a screen snip.
    Snip,
    /// Open Windows Settings.
    Settings,
    /// One of the other quick settings.
    Quick(Quick),
    /// Battery page: a power mode (index into [`POWER_MODES`]).
    PowerMode(usize),
    /// Battery page: sleep, restart or shut down ([`POWER_ACTIONS`]).
    Power(usize),
    /// The speaker icon: mute / unmute.
    Mute,
    /// A slider, with the value (0..=1) at that point.
    Track(Slider, f32),
    /// Sound page: a level, with the value (0..=1) at that point.
    Level(Knob, f32),
    /// Sound page: the name of an app, which mutes it.
    AppMute(usize),
    /// Sound page: a device name, which opens its list (true: microphone).
    Pick(bool),
    /// Calendar page: the pill that opens the timer page.
    TimerPage,
    /// Timer page: add 1, 5 or 15 minutes (0..=2), the main button (3),
    /// take a minute away (4), clear (5).
    TimerKey(usize),
    /// Timer page: the stopwatch's main button (0) and Reset (1).
    WatchKey(usize),
    /// Previous, play / pause, next.
    Media(usize),
    /// The media tile's progress line, with the fraction (0..=1) at that
    /// point.
    Seek(f32),
    /// On a list page.
    Back,
    /// The on / off switch; on the notifications page, "Clear all".
    Switch,
    Row(usize),
    /// The close mark of a notification.
    Dismiss(usize),
    /// Wi-Fi list: the "Disconnect" pill at the right of a row.
    Disconnect(usize),
    /// Password page: the field, "Show" / "Hide", "Cancel", "Connect".
    Field,
    Reveal,
    Cancel,
    Join,
    /// Background apps: an item of the open row menu (see [`APP_MENU`]).
    Menu(usize),
    /// Calendar: show the month this many months away.
    Month(i32),
    /// Calendar: back to the current month.
    Today,
    Footer,
}

/// Size of the opening a drop-down grows out of, under its bar item, DIPs.
const SEED: (f32, f32) = (72.0, 28.0);
/// Corner radius of the outline once it clears the shadow.
const FULL_RADIUS: f32 = K::RADIUS + K::MARGIN;

impl ControlHit {
    /// The tile to press down for this hit, if it is one.
    pub fn tile(self) -> Option<usize> {
        match self {
            Self::WifiToggle | Self::WifiList => Some(WIFI),
            Self::BluetoothToggle | Self::BluetoothList => Some(BLUETOOTH),
            other => PILLS
                .iter()
                .chain(ROUNDS.iter())
                .position(|g| *g == other)
                .map(|i| i + 2),
        }
    }
}

/// A level on the Sound page that is not one of the main sliders.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Knob {
    /// Input level of the microphone.
    Mic,
    /// Volume of the app in this row.
    App(usize),
}

/// Value of a Sound page level for a pointer at window x (DIPs), 0..=1.
pub fn knob_value(knob: Knob, x: f32) -> f32 {
    let cx = x - (K::RIGHT - K::OPEN_WIDTH);
    match knob {
        Knob::Mic => ((cx - TRACK_X) / TRACK_W).clamp(0.0, 1.0),
        Knob::App(_) => ((cx - APP_TRACK_X) / APP_TRACK_W).clamp(0.0, 1.0),
    }
}

/// How much of the media has played, 0..=1; `None` without a length.
pub fn seek_part(timeline: Option<(f64, f64)>) -> Option<f32> {
    let (at, length) = timeline?;
    (length > 0.0).then(|| (at / length).clamp(0.0, 1.0) as f32)
}

/// Value of a slider for a pointer at window x (DIPs), clamped to 0..=1.
pub fn slider_value(x: f32) -> f32 {
    ((x - (K::RIGHT - K::OPEN_WIDTH) - TRACK_X) / TRACK_W).clamp(0.0, 1.0)
}

/// Hit test the open control center; (x, y) in window DIPs.
/// The items of a background app's menu, in order.
pub const APP_MENU: [&str; 4] = ["Open", "Quit", "End task", "Show in folder"];
const MENU_W: f32 = 172.0;
const MENU_ITEM_H: f32 = 32.0;
const MENU_PAD: f32 = 5.0;
/// Width of the "more" button at the right of a background app's row.
const MORE_W: f32 = 36.0;

/// Where the menu of list row `row` sits: (x, y, width, height). Under the
/// row, or above it when there is no room below.
fn app_menu_rect(row: usize) -> (f32, f32, f32, f32) {
    let h = MENU_ITEM_H * APP_MENU.len() as f32 + MENU_PAD * 2.0;
    let x = K::OPEN_WIDTH - PAD - MENU_W;
    let below = HEADER_H + ROW_H * (row as f32 + 1.0) - 2.0;
    let y = if below + h <= FOOTER_Y + FOOTER_H - 6.0 {
        below
    } else {
        HEADER_H + ROW_H * row as f32 - h + 2.0
    };
    (x, y, MENU_W, h)
}

/// The item of row `row`'s open menu at a point in the window's DIPs.
pub fn app_menu_hit(row: usize, x: f32, y: f32) -> Option<usize> {
    let (cx, cy) = (x - (K::RIGHT - K::OPEN_WIDTH), y - K::TOP);
    let (mx, my, mw, mh) = app_menu_rect(row);
    if !(mx..mx + mw).contains(&cx) || !(my + MENU_PAD..my + mh - MENU_PAD).contains(&cy) {
        return None;
    }
    Some((((cy - my - MENU_PAD) / MENU_ITEM_H) as usize).min(APP_MENU.len() - 1))
}

pub fn hit(page: Page, x: f32, y: f32) -> Option<ControlHit> {
    let (cx, cy) = (x - (K::RIGHT - K::OPEN_WIDTH), y - K::TOP);
    let within = |l: f32, t: f32, w: f32, h: f32| cx >= l && cx < l + w && cy >= t && cy < t + h;
    if page == Page::Timer {
        if within(0.0, 0.0, 170.0, HEADER_H) {
            return Some(ControlHit::Back);
        }
        for (row, y0) in TIMER_KEYS_Y.into_iter().enumerate() {
            for i in 0..3 {
                if within(PAD + i as f32 * (SEG_W + SEG_GAP), y0, SEG_W, SEG_H) {
                    return Some(ControlHit::TimerKey(row * 3 + i));
                }
            }
        }
        for i in 0..2 {
            let x0 = PAD + i as f32 * (WATCH_KEY_W + SEG_GAP);
            if within(x0, WATCH_KEYS_Y, WATCH_KEY_W, SEG_H) {
                return Some(ControlHit::WatchKey(i));
            }
        }
        return None;
    }
    if page == Page::Calendar {
        if within(TIMER_PILL.0, TIMER_PILL.1, TIMER_PILL.2, TIMER_PILL.3) {
            return Some(ControlHit::TimerPage);
        }
        if within(0.0, FOOTER_Y, K::OPEN_WIDTH, FOOTER_H) {
            return Some(ControlHit::Footer);
        }
        for (x0, delta) in CAL_NAV_X.into_iter().zip([-1, 1]) {
            if within(x0, CAL_MONTH_Y, CAL_NAV, CAL_NAV) {
                return Some(ControlHit::Month(delta));
            }
        }
        if within(0.0, 0.0, K::OPEN_WIDTH, CAL_TOP_H) {
            return Some(ControlHit::Today);
        }
        return None;
    }
    if matches!(page, Page::Sound | Page::Battery) {
        if within(0.0, 0.0, 170.0, HEADER_H) {
            return Some(ControlHit::Back);
        }
        if within(0.0, FOOTER_Y, K::OPEN_WIDTH, FOOTER_H) {
            return Some(ControlHit::Footer);
        }
        if page == Page::Battery {
            for i in 0..3 {
                let x0 = PAD + i as f32 * (SEG_W + SEG_GAP);
                if within(x0, MODE_Y, SEG_W, SEG_H) {
                    return Some(ControlHit::PowerMode(i));
                }
                if within(x0, POWER_Y, SEG_W, SEG_H) {
                    return Some(ControlHit::Power(i));
                }
            }
            for (i, y0) in BATTERY_ROW_Y.into_iter().enumerate() {
                if within(PAD, y0, K::OPEN_WIDTH - PAD * 2.0, BATTERY_ROW_H) {
                    return Some(ControlHit::Row(i));
                }
            }
        }
        if page == Page::Sound {
            if within(TRACK_X - 6.0, SOUND_TRACK_Y - 16.0, TRACK_W + 18.0, 32.0) {
                return Some(ControlHit::Track(Slider::Volume, slider_value(x)));
            }
            if within(KNOB_ICON.0, SOUND_TRACK_Y - 16.0, KNOB_ICON.1, 32.0) {
                return Some(ControlHit::Mute);
            }
            if within(PAD, OUT_CAP_Y - 5.0, K::OPEN_WIDTH - PAD * 2.0, 24.0) {
                return Some(ControlHit::Pick(false));
            }
            if within(PAD, MIC_CAP_Y - 5.0, K::OPEN_WIDTH - PAD * 2.0, 24.0) {
                return Some(ControlHit::Pick(true));
            }
            if within(TRACK_X - 6.0, MIC_TRACK_Y - 16.0, TRACK_W + 18.0, 32.0) {
                return Some(ControlHit::Level(Knob::Mic, knob_value(Knob::Mic, x)));
            }
            if within(KNOB_ICON.0, MIC_TRACK_Y - 16.0, KNOB_ICON.1, 32.0) {
                return Some(ControlHit::Mic);
            }
            if cy >= APP_Y0 && cy < APP_Y0 + APP_H * MAX_APPS as f32 {
                let row = ((cy - APP_Y0) / APP_H) as usize;
                if (APP_TRACK_X - 8.0..APP_TRACK_X + APP_TRACK_W + 12.0).contains(&cx) {
                    let knob = Knob::App(row);
                    return Some(ControlHit::Level(knob, knob_value(knob, x)));
                }
                if (PAD..PAD + APP_NAME_W + 8.0).contains(&cx) {
                    return Some(ControlHit::AppMute(row));
                }
            }
        }
        return None;
    }
    if page != Page::Main {
        if within(0.0, 0.0, 170.0, HEADER_H) {
            return Some(ControlHit::Back);
        }
        if page == Page::WifiKey {
            let (fx, fy, fw, fh) = KEY_FIELD;
            if within(fx + fw - KEY_SHOW_W, fy, KEY_SHOW_W, fh) {
                return Some(ControlHit::Reveal);
            }
            if within(fx, fy, fw, fh) {
                return Some(ControlHit::Field);
            }
            if within(PAD, KEY_BTN_Y, KEY_BTN_W, KEY_BTN_H) {
                return Some(ControlHit::Cancel);
            }
            if within(PAD + KEY_BTN_W + 8.0, KEY_BTN_Y, KEY_BTN_W, KEY_BTN_H) {
                return Some(ControlHit::Join);
            }
            if within(0.0, FOOTER_Y, K::OPEN_WIDTH, FOOTER_H) {
                return Some(ControlHit::Footer);
            }
            return None;
        }
        // Only pages that have a switch (or "Clear all") there.
        if matches!(page, Page::Wifi | Page::Bluetooth | Page::Notifications)
            && within(K::OPEN_WIDTH - 112.0, 8.0, 100.0, HEADER_H - 16.0)
        {
            return Some(ControlHit::Switch);
        }
        if within(0.0, FOOTER_Y, K::OPEN_WIDTH, FOOTER_H) {
            return Some(ControlHit::Footer);
        }
        if !within(0.0, HEADER_H, K::OPEN_WIDTH, FOOTER_Y - HEADER_H) {
            return None;
        }
        if page == Page::Notifications {
            let row = ((cy - HEADER_H) / NOTICE_H) as usize;
            let low = cy - HEADER_H - NOTICE_H * row as f32 >= 30.0;
            return Some(if low && cx >= K::OPEN_WIDTH - PAD - 36.0 {
                ControlHit::Dismiss(row)
            } else {
                ControlHit::Row(row)
            });
        }
        let row = ((cy - HEADER_H) / ROW_H) as usize;
        let pill = match page {
            Page::Wifi | Page::Bluetooth => cx >= DISCONNECT.0 - 4.0,
            Page::Apps => cx >= K::OPEN_WIDTH - PAD - MORE_W - 4.0,
            _ => false,
        };
        return Some(if pill {
            ControlHit::Disconnect(row)
        } else {
            ControlHit::Row(row)
        });
    }
    for i in 0..TILES {
        let (l, t, w, h) = slot(i);
        if within(l, t, w, h) {
            let icon = cx < l + ICON_ZONE;
            return Some(match (i, icon) {
                (WIFI, true) => ControlHit::WifiToggle,
                (WIFI, false) => ControlHit::WifiList,
                (BLUETOOTH, true) => ControlHit::BluetoothToggle,
                (BLUETOOTH, false) => ControlHit::BluetoothList,
                _ => tile_hit(i),
            });
        }
    }
    if within(
        RIGHT_X + SEEK_X - 4.0,
        PAD + SEEK_Y - 6.0,
        SEEK_W + 8.0,
        11.0,
    ) {
        let at = (cx - RIGHT_X - SEEK_X) / SEEK_W;
        return Some(ControlHit::Seek(at.clamp(0.0, 1.0)));
    }
    for i in 0..3 {
        let bx = RIGHT_X + COL * 0.5 + (i as f32 - 1.0) * MEDIA_BUTTON_DX;
        let half = MEDIA_BUTTON * 0.5;
        if within(
            bx - half,
            PAD + MEDIA_BUTTON_Y - half,
            MEDIA_BUTTON,
            MEDIA_BUTTON,
        ) {
            return Some(ControlHit::Media(i));
        }
    }
    for (slider, y0) in [Slider::Brightness, Slider::Volume].into_iter().zip(CARD_Y) {
        // The lower half of the card, so the thin track is easy to grab.
        if within(TRACK_X - 6.0, y0 + 24.0, TRACK_W + 12.0, CARD_H - 24.0) {
            return Some(ControlHit::Track(slider, slider_value(x)));
        }
        if slider == Slider::Volume && within(PAD, y0 + 24.0, 38.0, CARD_H - 24.0) {
            return Some(ControlHit::Mute);
        }
    }
    None
}

/// The area to light up under the pointer for a hit, in DIPs from the open
/// shape's corner: (x, y, width, height, corner radius). `rows` is how many
/// list rows exist on the page.
pub fn hover_rect(page: Page, hit: ControlHit, rows: usize) -> Option<(f32, f32, f32, f32, f32)> {
    let wide = K::OPEN_WIDTH - PAD * 2.0;
    if let (Page::Main, Some(i)) = (page, hit.tile()) {
        let (x, y, w, h) = slot(i);
        let r = h * 0.5;
        return Some((x, y, w, h, r));
    }
    Some(match (page, hit) {
        (Page::Main, ControlHit::Media(i)) => (
            RIGHT_X + COL * 0.5 + (i as f32 - 1.0) * MEDIA_BUTTON_DX - MEDIA_BUTTON * 0.5,
            PAD + MEDIA_BUTTON_Y - MEDIA_BUTTON * 0.5,
            MEDIA_BUTTON,
            MEDIA_BUTTON,
            12.0,
        ),
        (Page::Main, ControlHit::Mute) => (
            PAD + 9.0,
            CARD_Y[1] + TRACK_DY + TRACK_H * 0.5 - 15.0,
            30.0,
            30.0,
            10.0,
        ),
        (Page::Main, _) => return None,
        (Page::Calendar, ControlHit::Month(delta)) => (
            CAL_NAV_X[usize::from(delta > 0)],
            CAL_MONTH_Y,
            CAL_NAV,
            CAL_NAV,
            10.0,
        ),
        (Page::Calendar, ControlHit::Today) => (PAD, 10.0, wide, CAL_TOP_H - 18.0, 18.0),
        (Page::Calendar, ControlHit::Footer) => {
            (PAD, FOOTER_Y + 5.0, wide - TIMER_PILL.2 - 8.0, 30.0, 10.0)
        }
        (Page::Calendar, ControlHit::TimerPage) => (
            TIMER_PILL.0,
            TIMER_PILL.1,
            TIMER_PILL.2,
            TIMER_PILL.3,
            TIMER_PILL.3 * 0.5,
        ),
        (Page::Calendar, _) => return None,
        (Page::Timer, ControlHit::Back) => (10.0, 12.0, 32.0, 32.0, 10.0),
        (Page::Timer, ControlHit::TimerKey(i)) if i < 6 => (
            PAD + (i % 3) as f32 * (SEG_W + SEG_GAP),
            TIMER_KEYS_Y[i / 3],
            SEG_W,
            SEG_H,
            SEG_H * 0.5,
        ),
        (Page::Timer, ControlHit::WatchKey(i)) if i < 2 => (
            PAD + i as f32 * (WATCH_KEY_W + SEG_GAP),
            WATCH_KEYS_Y,
            WATCH_KEY_W,
            SEG_H,
            SEG_H * 0.5,
        ),
        (Page::Timer, _) => return None,
        (Page::Sound, ControlHit::Mute) => (KNOB_ICON.0, SOUND_TRACK_Y - 16.0, 34.0, 32.0, 10.0),
        (Page::Sound, ControlHit::Pick(input)) => (
            PAD,
            if input { MIC_CAP_Y } else { OUT_CAP_Y } - 5.0,
            wide,
            24.0,
            8.0,
        ),
        (Page::Sound, ControlHit::Mic) => (KNOB_ICON.0, MIC_TRACK_Y - 16.0, 34.0, 32.0, 10.0),
        (Page::Sound, ControlHit::AppMute(i)) if i < rows => (
            PAD,
            APP_Y0 + APP_H * i as f32 + 4.0,
            APP_NAME_W + 8.0,
            APP_H - 8.0,
            10.0,
        ),
        (Page::Sound | Page::Battery, ControlHit::Footer) => {
            (PAD, FOOTER_Y + 5.0, wide, 30.0, 10.0)
        }
        (Page::Sound | Page::Battery, ControlHit::Back) => (10.0, 12.0, 32.0, 32.0, 10.0),
        (Page::Battery, ControlHit::PowerMode(i)) => (
            PAD + i as f32 * (SEG_W + SEG_GAP),
            MODE_Y,
            SEG_W,
            SEG_H,
            SEG_H * 0.5,
        ),
        (Page::Battery, ControlHit::Power(i)) => (
            PAD + i as f32 * (SEG_W + SEG_GAP),
            POWER_Y,
            SEG_W,
            SEG_H,
            SEG_H * 0.5,
        ),
        (Page::Battery, ControlHit::Row(i)) if i < 2 => {
            (PAD, BATTERY_ROW_Y[i], wide, BATTERY_ROW_H, 14.0)
        }
        (Page::Sound | Page::Battery, _) => return None,
        (_, ControlHit::Back) => (10.0, 12.0, 32.0, 32.0, 10.0),
        (Page::Notifications, ControlHit::Switch) if rows > 0 => {
            (CLEAR.0, CLEAR.1, CLEAR.2, CLEAR.3, CLEAR.3 * 0.5)
        }
        (Page::Notifications, ControlHit::Row(i)) if i < rows => (
            PAD,
            HEADER_H + NOTICE_H * i as f32 + 4.0,
            wide,
            NOTICE_H - 8.0,
            18.0,
        ),
        (Page::Apps, ControlHit::Disconnect(i)) if i < rows => (
            K::OPEN_WIDTH - PAD - MORE_W,
            HEADER_H + ROW_H * i as f32 + 5.0,
            MORE_W,
            ROW_H - 10.0,
            (ROW_H - 10.0) * 0.5,
        ),
        (Page::Wifi, ControlHit::Disconnect(i)) if i < rows => (
            PAD,
            HEADER_H + ROW_H * i as f32 + 2.0,
            wide,
            ROW_H - 4.0,
            11.0,
        ),
        (Page::Notifications, ControlHit::Dismiss(i)) if i < rows => (
            K::OPEN_WIDTH - PAD - 33.0,
            HEADER_H + NOTICE_H * i as f32 + 33.0,
            24.0,
            24.0,
            12.0,
        ),
        (
            Page::Wifi | Page::Bluetooth | Page::Output | Page::Input | Page::Apps,
            ControlHit::Row(i),
        ) if i < rows => (
            PAD,
            HEADER_H + ROW_H * i as f32 + 2.0,
            wide,
            ROW_H - 4.0,
            11.0,
        ),
        (Page::WifiKey, ControlHit::Reveal) => (
            KEY_FIELD.0 + KEY_FIELD.2 - KEY_SHOW_W + 2.0,
            KEY_FIELD.1 + 5.0,
            KEY_SHOW_W - 7.0,
            KEY_FIELD.3 - 10.0,
            10.0,
        ),
        (Page::WifiKey, ControlHit::Cancel) => {
            (PAD, KEY_BTN_Y, KEY_BTN_W, KEY_BTN_H, KEY_BTN_H * 0.5)
        }
        (Page::WifiKey, ControlHit::Join) => (
            PAD + KEY_BTN_W + 8.0,
            KEY_BTN_Y,
            KEY_BTN_W,
            KEY_BTN_H,
            KEY_BTN_H * 0.5,
        ),
        (_, ControlHit::Footer) => (PAD, FOOTER_Y + 5.0, wide, 30.0, 10.0),
        _ => return None,
    })
}

const NAME: TextStyle = TextStyle {
    size: 13.0,
    weight: 600,
    tabular: false,
};
const SMALL: TextStyle = TextStyle {
    size: 11.5,
    weight: 400,
    tabular: false,
};
const HEAD: TextStyle = TextStyle {
    size: 14.5,
    weight: 600,
    tabular: false,
};
const ROW: TextStyle = TextStyle {
    size: 13.0,
    weight: 400,
    tabular: false,
};

/// Four bars; as many lit as the signal deserves.
fn signal_bars(p: &Painter, x: f32, cy: f32, signal: u8, t: Theme) {
    let lit = 1 + usize::from(signal >= 35) + usize::from(signal >= 60) + usize::from(signal >= 80);
    for i in 0..4 {
        let bar = 4.0 + i as f32 * 3.0;
        let ink = if i < lit {
            t.text
        } else {
            t.text.with_alpha(0.22)
        };
        p.fill_round_rect(x + i as f32 * 4.5, cy + 6.5 - bar, 3.0, bar, 1.0, ink);
    }
}

/// A tile's plate: a soft fill with a faint rim.
fn plate(p: &Painter, w: f32, h: f32, r: f32, t: Theme) {
    p.fill_round_rect(0.0, 0.0, w, h, r, t.text.with_alpha(0.075));
    p.stroke_round_rect(
        0.5,
        0.5,
        w - 1.0,
        h - 1.0,
        r - 0.5,
        1.0,
        t.text.with_alpha(0.07),
    );
}

/// The round icon of a tile: bright when on.
fn disc(p: &Painter, cx: f32, cy: f32, icon: char, state: Toggle, t: Theme) -> Result<()> {
    let (fill, ink) = match state {
        Toggle::On => (t.text, t.surface),
        Toggle::Off => (t.text.with_alpha(0.14), t.text),
        Toggle::Unavailable => (t.text.with_alpha(0.07), t.text_dim.with_alpha(0.6)),
    };
    p.fill_circle(cx, cy, 21.0, fill);
    p.icon(icon, cx, cy, 18.0, ink)
}

/// A pill tile: icon, name, and one line of state under it.
fn tile(p: &Painter, icon: char, label: &str, line: &str, state: Toggle, t: Theme) -> Result<()> {
    plate(p, COL, TILE_H, TILE_H * 0.5, t);
    disc(p, 32.0, TILE_H * 0.5, icon, state, t)?;
    let wide = COL - 62.0 - 12.0;
    let ink = if state == Toggle::Unavailable {
        t.text_dim
    } else {
        t.text
    };
    if line.is_empty() {
        let (_, th) = p.measure(label, NAME)?;
        return p.text(label, 62.0, (TILE_H - th) * 0.5, NAME, wide, ink);
    }
    p.text(label, 62.0, 14.0, NAME, wide, ink)?;
    p.text(line, 62.0, 33.0, SMALL, wide, t.text_dim)
}

/// A quick setting with a state of its own: a pill like the radio tiles.
/// One with nothing to show is a round tile with its icon. (The user asked
/// for round tiles without labels, and bigger ones for what matters.)
fn cell(p: &Painter, hit: ControlHit, s: &ControlView, t: Theme) -> Result<()> {
    let on_off = |on: bool| if on { Toggle::On } else { Toggle::Off };
    let word = |on: bool| if on { "On" } else { "Off" };
    let icon = match hit {
        ControlHit::Mic => {
            let (state, line) = match s.mic {
                Some(false) => (Toggle::On, "On"),
                Some(true) => (Toggle::Off, "Muted"),
                None => (Toggle::Unavailable, "Not found"),
            };
            return tile(p, glyph::MIC, "Microphone", line, state, t);
        }
        ControlHit::Awake => {
            let on = s.awake;
            return tile(p, glyph::AWAKE, "Keep awake", word(on), on_off(on), t);
        }
        ControlHit::Quick(Quick::Hotspot) => {
            let line = match s.quick.hotspot {
                Toggle::On => "On",
                Toggle::Off => "Off",
                Toggle::Unavailable => "Not available",
            };
            return tile(p, glyph::HOTSPOT, "Hotspot", line, s.quick.hotspot, t);
        }
        ControlHit::Quick(Quick::Saver) => {
            let on = s.quick.saver;
            return tile(p, glyph::SAVER, "Energy saver", word(on), on_off(on), t);
        }
        ControlHit::Snip => glyph::SNIP,
        ControlHit::Lock => glyph::LOCK,
        ControlHit::Settings => glyph::SETTINGS,
        ControlHit::Quick(q) => match q {
            Quick::Airplane => glyph::AIRPLANE,
            Quick::NightLight => glyph::NIGHT,
            Quick::Nearby => glyph::NEARBY,
            Quick::Project => glyph::PROJECT,
            Quick::Cast => glyph::CAST,
            Quick::Access => glyph::ACCESS,
            Quick::Captions => glyph::CAPTIONS,
            Quick::Focus => glyph::FOCUS,
            Quick::Display | Quick::Hotspot | Quick::Saver => glyph::DISPLAY,
        },
        _ => return Ok(()),
    };
    let r = ROUND * 0.5;
    p.fill_circle(r, r, r, t.text.with_alpha(0.075));
    p.stroke_circle(r, r, r - 0.5, 1.0, t.text.with_alpha(0.07));
    p.icon(icon, r, r, 19.0, t.text)
}

fn draw_calendar(p: &Painter, s: &ControlView, t: Theme) -> Result<()> {
    let c = &s.calendar;
    let wide = K::OPEN_WIDTH - PAD * 2.0;
    let rule = |y: f32| p.fill_round_rect(PAD, y, wide, 1.0, 0.5, t.text.with_alpha(0.10));
    // Today, large.
    let big = TextStyle {
        size: 24.0,
        weight: 600,
        tabular: true,
    };
    p.text(&c.weekday, PAD + 10.0, 16.0, SMALL, 180.0, t.accent)?;
    p.text(&c.date, PAD + 10.0, 34.0, big, 220.0, t.text)?;
    let (tw, _) = p.measure(&c.time, big)?;
    p.text(
        &c.time,
        PAD + wide - 10.0 - tw,
        34.0,
        big,
        f32::INFINITY,
        t.text_dim,
    )?;
    rule(CAL_TOP_H);
    // The month on show, and the arrows.
    let (_, th) = p.measure(&c.title, HEAD)?;
    p.text(
        &c.title,
        PAD + 10.0,
        CAL_MONTH_Y + (CAL_NAV - th) * 0.5,
        HEAD,
        200.0,
        t.text,
    )?;
    for (x, forward) in CAL_NAV_X.into_iter().zip([false, true]) {
        let (cx, cy) = (x + CAL_NAV * 0.5, CAL_MONTH_Y + CAL_NAV * 0.5);
        let dx = if forward { 2.6 } else { -2.6 };
        p.path(
            &[
                Seg::Move(cx - dx, cy - 5.2),
                Seg::Line(cx + dx, cy),
                Seg::Line(cx - dx, cy + 5.2),
            ],
            false,
            1.6,
            t.text_dim,
        )?;
    }
    for (i, name) in c.day_names.iter().enumerate() {
        let (w, _) = p.measure(name, SMALL)?;
        let x = PAD + CAL_CELL_W * (i as f32 + 0.5) - w * 0.5;
        p.text(name, x, CAL_NAMES_Y, SMALL, f32::INFINITY, t.text_dim)?;
    }
    let day = TextStyle {
        size: 13.0,
        weight: 500,
        tabular: true,
    };
    for (i, (y, m, d)) in island_core::calendar::grid(c.year, c.month, c.first_day)
        .into_iter()
        .enumerate()
    {
        let cx = PAD + CAL_CELL_W * ((i % 7) as f32 + 0.5);
        let cy = CAL_GRID_Y + CAL_CELL_H * ((i / 7) as f32 + 0.5);
        let today = (y, m, d) == c.today;
        let ink = if today {
            p.fill_circle(cx, cy, 16.0, t.accent);
            t.surface
        } else if m == c.month {
            t.text
        } else {
            t.text.with_alpha(0.26)
        };
        let label = d.to_string();
        let (w, h) = p.measure(&label, day)?;
        p.text(&label, cx - w * 0.5, cy - h * 0.5, day, f32::INFINITY, ink)?;
    }
    rule(FOOTER_Y);
    // The way to the timer page; while a timer counts it shows the time.
    let (px, py, pw, ph) = TIMER_PILL;
    p.fill_round_rect(px, py, pw, ph, ph * 0.5, t.text.with_alpha(0.075));
    p.icon(glyph::TIMER, px + 18.0, py + ph * 0.5, 15.0, t.text)?;
    let idle = s.timer.phase == island_core::timer::TimerPhase::Idle;
    let label = if !idle {
        s.timer.time.as_str()
    } else if s.timer.watch_running {
        s.timer.watch.as_str()
    } else {
        "Timer"
    };
    let tab = TextStyle {
        tabular: true,
        ..NAME
    };
    let (_, lh) = p.measure(label, tab)?;
    p.text(
        label,
        px + 32.0,
        py + (ph - lh) * 0.5,
        tab,
        pw - 40.0,
        t.text,
    )?;
    p.text(
        "Date & time settings\u{2026}",
        PAD + 6.0,
        FOOTER_Y + 11.0,
        ROW,
        220.0,
        t.text,
    )
}

/// The label of the timer's main button, and whether it can be pressed.
pub fn timer_main(v: &crate::TimerView) -> (&'static str, bool) {
    use island_core::timer::TimerPhase as P;
    match v.phase {
        P::Idle => ("Start", v.can_start),
        P::Running => ("Pause", true),
        P::Paused => ("Resume", true),
        P::Done => ("Dismiss", true),
    }
}

fn draw_timer(p: &Painter, s: &ControlView, t: Theme) -> Result<()> {
    use island_core::timer::TimerPhase;
    let v = &s.timer;
    let wide = K::OPEN_WIDTH - PAD * 2.0;
    let rule = |y: f32| p.fill_round_rect(PAD, y, wide, 1.0, 0.5, t.text.with_alpha(0.10));
    let big = TextStyle {
        size: 44.0,
        weight: 600,
        tabular: true,
    };
    // A pill button: `lit` filled, `off` with nothing to do.
    let key = |x: f32, y: f32, w: f32, name: &str, lit: bool, off: bool| -> Result<()> {
        let (fill, ink) = if off {
            (t.text.with_alpha(0.04), t.text.with_alpha(0.3))
        } else if lit {
            (t.text.with_alpha(0.94), t.surface)
        } else {
            (t.text.with_alpha(0.075), t.text)
        };
        p.fill_round_rect(x, y, w, SEG_H, SEG_H * 0.5, fill);
        let (tw, th) = p.measure(name, NAME)?;
        p.text(
            name,
            x + (w - tw) * 0.5,
            y + (SEG_H - th) * 0.5,
            NAME,
            w,
            ink,
        )
    };
    let centred = |text: &str, y: f32, h: f32, ink| -> Result<()> {
        let (tw, th) = p.measure(text, big)?;
        p.text(
            text,
            (K::OPEN_WIDTH - tw) * 0.5,
            y + (h - th) * 0.5,
            big,
            f32::INFINITY,
            ink,
        )
    };
    p.icon(glyph::BACK, 26.0, 28.0, 12.0, t.text_dim)?;
    p.text("Timer", 42.0, 17.0, HEAD, 160.0, t.text)?;
    rule(HEADER_H - 5.0);
    let (word, ink) = match v.phase {
        TimerPhase::Done => ("Finished", t.accent),
        TimerPhase::Paused => ("Paused", t.text_dim),
        _ => ("", t.text),
    };
    centred(&v.time, TIMER_BAND_Y, TIMER_BAND_H, ink)?;
    if !word.is_empty() {
        let (ww, _) = p.measure(word, SMALL)?;
        let y = TIMER_BAND_Y + TIMER_BAND_H + 2.0;
        p.text(
            word,
            (K::OPEN_WIDTH - ww) * 0.5,
            y,
            SMALL,
            200.0,
            t.text_dim,
        )?;
    }
    let (main, live) = timer_main(v);
    let adds = TIMER_ADDS.map(|m| format!("+{m} min"));
    let names = [
        adds[0].as_str(),
        adds[1].as_str(),
        adds[2].as_str(),
        main,
        "\u{2212}1 min",
        "Clear",
    ];
    for (i, name) in names.into_iter().enumerate() {
        let x = PAD + (i % 3) as f32 * (SEG_W + SEG_GAP);
        key(x, TIMER_KEYS_Y[i / 3], SEG_W, name, i == 3, i == 3 && !live)?;
    }
    rule(WATCH_CAP_Y - 12.0);
    p.text("Stopwatch", PAD + 6.0, WATCH_CAP_Y, SMALL, wide, t.text_dim)?;
    centred(&v.watch, WATCH_BAND_Y, TIMER_BAND_H, t.text)?;
    let go = if v.watch_running { "Stop" } else { "Start" };
    key(PAD, WATCH_KEYS_Y, WATCH_KEY_W, go, true, false)?;
    key(
        PAD + WATCH_KEY_W + SEG_GAP,
        WATCH_KEYS_Y,
        WATCH_KEY_W,
        "Reset",
        false,
        v.watch_zero,
    )
}

/// The sound and battery pages: one large reading and its control.
fn draw_reading(p: &Painter, page: Page, s: &ControlView, t: Theme) -> Result<()> {
    let wide = K::OPEN_WIDTH - PAD * 2.0;
    let rule = |y: f32| p.fill_round_rect(PAD, y, wide, 1.0, 0.5, t.text.with_alpha(0.10));
    let big = TextStyle {
        size: 34.0,
        weight: 600,
        tabular: true,
    };
    p.icon(glyph::BACK, 26.0, 28.0, 12.0, t.text_dim)?;
    rule(HEADER_H - 5.0);
    rule(FOOTER_Y);
    let footer = |text: &str| p.text(text, PAD + 6.0, FOOTER_Y + 11.0, ROW, 260.0, t.text);
    if page == Page::Sound {
        p.text("Sound", 42.0, 17.0, HEAD, 160.0, t.text)?;
        let Some((level, muted)) = s.volume else {
            p.text(
                "No output device",
                PAD + 6.0,
                HEADER_H + 10.0,
                ROW,
                wide,
                t.text_dim,
            )?;
            return footer("Sound settings\u{2026}");
        };
        let caption = |label: &str, name: &str, y: f32| -> Result<()> {
            p.text(label, PAD + 6.0, y, SMALL, 110.0, t.text_dim)?;
            if !name.is_empty() {
                // The name opens the list of devices: a small arrow says so.
                let (w, h) = p.measure(name, SMALL)?;
                let w = w.min(wide - 126.0);
                p.text(name, PAD + wide - 20.0 - w, y, SMALL, w + 1.0, t.text)?;
                let (aw, ah) = p.measure("\u{203A}", ROW)?;
                p.text(
                    "\u{203A}",
                    PAD + wide - 6.0 - aw,
                    y + (h - ah) * 0.5 - 1.0,
                    ROW,
                    f32::INFINITY,
                    t.text_dim,
                )?;
            }
            Ok(())
        };
        // A slider: track, fill, knob and the reading at its right.
        let level_row = |x: f32, w: f32, y: f32, level: f32, muted: bool| -> Result<()> {
            let shown = if muted { 0.0 } else { level.clamp(0.0, 1.0) };
            let ink = if muted { t.text_dim } else { t.text };
            p.fill_round_rect(x, y - 3.0, w, 6.0, 3.0, t.text.with_alpha(0.16));
            p.fill_round_rect(x, y - 3.0, (w * shown).max(6.0), 6.0, 3.0, ink);
            p.fill_circle(x + w * shown, y, 7.0, ink);
            let reading = if muted {
                "Off".to_owned()
            } else {
                format!("{}%", (level * 100.0).round() as u32)
            };
            let (rw, rh) = p.measure(&reading, SMALL)?;
            p.text(
                &reading,
                PAD + wide - 4.0 - rw,
                y - rh * 0.5,
                SMALL,
                f32::INFINITY,
                t.text_dim,
            )
        };
        caption("Output", &s.sound.output, OUT_CAP_Y)?;
        let icon = if muted { glyph::MUTE } else { glyph::VOLUME };
        let ink = if muted { t.accent } else { t.text };
        p.icon(icon, PAD + 17.0, SOUND_TRACK_Y, 14.0, ink)?;
        level_row(TRACK_X, TRACK_W, SOUND_TRACK_Y, level, muted)?;
        rule(MIC_CAP_Y - 10.0);
        caption("Microphone", &s.sound.input, MIC_CAP_Y)?;
        match s.sound.mic {
            Some((level, muted)) => {
                let ink = if muted { t.accent } else { t.text };
                p.icon(glyph::MIC, PAD + 17.0, MIC_TRACK_Y, 14.0, ink)?;
                level_row(TRACK_X, TRACK_W, MIC_TRACK_Y, level, muted)?;
            }
            None => p.text(
                "No microphone",
                PAD + 6.0,
                MIC_TRACK_Y - 9.0,
                ROW,
                wide,
                t.text_dim,
            )?,
        }
        rule(APPS_CAP_Y - 10.0);
        caption("Apps", "", APPS_CAP_Y)?;
        if s.sound.apps.is_empty() {
            p.text(
                "No app is playing sound",
                PAD + 6.0,
                APP_Y0 + 10.0,
                ROW,
                wide,
                t.text_dim,
            )?;
        }
        for (i, (name, level, muted)) in s.sound.apps.iter().take(MAX_APPS).enumerate() {
            let y = APP_Y0 + APP_H * (i as f32 + 0.5);
            let ink = if *muted { t.text_dim } else { t.text };
            let (_, th) = p.measure(name, ROW)?;
            p.text(name, PAD + 6.0, y - th * 0.5, ROW, APP_NAME_W - 4.0, ink)?;
            level_row(APP_TRACK_X, APP_TRACK_W, y, *level, *muted)?;
        }
        return footer("Sound settings\u{2026}");
    }
    p.text("Battery", 42.0, 17.0, HEAD, 160.0, t.text)?;
    let Some((percent, charging, on_ac)) = s.battery else {
        p.text(
            "This PC has no battery",
            PAD + 6.0,
            HEADER_H + 10.0,
            ROW,
            wide,
            t.text_dim,
        )?;
        return footer("Power settings\u{2026}");
    };
    let reading = percent.map_or("\u{2013}".to_owned(), |pc| format!("{pc}%"));
    p.text(&reading, PAD + 8.0, BIG_Y, big, wide, t.text)?;
    let state = match (charging, on_ac) {
        (true, _) => "Charging",
        (false, true) => "Plugged in",
        (false, false) => "On battery",
    };
    let (sw, _) = p.measure(state, ROW)?;
    let ink = if charging { t.accent } else { t.text_dim };
    p.text(
        state,
        PAD + wide - 8.0 - sw,
        BIG_Y + 20.0,
        ROW,
        f32::INFINITY,
        ink,
    )?;
    let (x, y, w, h) = (PAD + 8.0, BATTERY_BAR_Y, wide - 16.0, 14.0);
    p.fill_round_rect(x, y, w, h, 7.0, t.text.with_alpha(0.14));
    if let Some(pc) = percent {
        let fill = (w * f32::from(pc.min(100)) / 100.0).max(h);
        p.fill_round_rect(x, y, fill, h, 7.0, if charging { t.accent } else { t.text });
    }
    if let (Some(left), false) = (s.battery_left, on_ac) {
        let (hours, minutes) = (left / 3600, left / 60 % 60);
        let text = if hours > 0 {
            format!("About {hours} h {minutes} min left")
        } else {
            format!("About {minutes} min left")
        };
        let (tw, _) = p.measure(&text, SMALL)?;
        p.text(
            &text,
            PAD + wide - 8.0 - tw,
            BIG_Y + 2.0,
            SMALL,
            wide,
            t.text_dim,
        )?;
    }
    // A row of three pills; `lit` is filled, `hot` is the one armed in red.
    let pills = |y: f32, names: [&str; 3], lit: Option<usize>, hot: Option<usize>| -> Result<()> {
        for (i, name) in names.into_iter().enumerate() {
            let x = PAD + i as f32 * (SEG_W + SEG_GAP);
            let (name, fill, ink) = if hot == Some(i) {
                ("Confirm", crate::theme::Rgba::rgb(0xE5484D), t.text)
            } else if lit == Some(i) {
                (name, t.text.with_alpha(0.94), t.surface)
            } else {
                (name, t.text.with_alpha(0.075), t.text)
            };
            p.fill_round_rect(x, y, SEG_W, SEG_H, SEG_H * 0.5, fill);
            let (tw, th) = p.measure(name, NAME)?;
            p.text(
                name,
                x + (SEG_W - tw) * 0.5,
                y + (SEG_H - th) * 0.5,
                NAME,
                SEG_W,
                ink,
            )?;
        }
        Ok(())
    };
    // Power mode: only when Windows lets it be read.
    if s.quick.power_mode.is_some() {
        p.text("Power mode", PAD + 6.0, MODE_CAP_Y, SMALL, wide, t.text_dim)?;
        pills(MODE_Y, POWER_MODES, s.quick.power_mode, None)?;
    }
    let saver = if s.quick.saver { "On" } else { "Off" };
    for (i, (name, value)) in [("Energy saver", saver), ("Battery usage", "")]
        .into_iter()
        .enumerate()
    {
        let y = BATTERY_ROW_Y[i];
        p.fill_round_rect(PAD, y, wide, BATTERY_ROW_H, 14.0, t.text.with_alpha(0.055));
        let (_, th) = p.measure(name, ROW)?;
        let ty = y + (BATTERY_ROW_H - th) * 0.5;
        p.text(name, PAD + 14.0, ty, ROW, 200.0, t.text)?;
        let (vw, _) = p.measure(value, ROW)?;
        p.text(value, PAD + wide - 30.0 - vw, ty, ROW, 120.0, t.text_dim)?;
        // Opens Windows' own page.
        p.text(
            "\u{203A}",
            PAD + wide - 20.0,
            ty - 1.0,
            ROW,
            20.0,
            t.text_dim,
        )?;
    }
    p.text("Power", PAD + 6.0, POWER_CAP_Y, SMALL, wide, t.text_dim)?;
    pills(POWER_Y, POWER_ACTIONS, None, s.power_armed)?;
    footer("Power settings\u{2026}")
}

fn draw_list(p: &Painter, page: Page, s: &ControlView, t: Theme) -> Result<()> {
    if page == Page::Calendar {
        return draw_calendar(p, s, t);
    }
    if page == Page::Timer {
        return draw_timer(p, s, t);
    }
    if matches!(page, Page::Sound | Page::Battery) {
        return draw_reading(p, page, s, t);
    }
    let wide = K::OPEN_WIDTH - PAD * 2.0 - 12.0;
    let rule = |y: f32| {
        p.fill_round_rect(
            PAD,
            y,
            K::OPEN_WIDTH - PAD * 2.0,
            1.0,
            0.5,
            t.text.with_alpha(0.10),
        );
    };
    let message = |text: &str| p.text(text, PAD + 6.0, HEADER_H + 10.0, ROW, wide, t.text_dim);
    p.icon(glyph::BACK, 26.0, 28.0, 12.0, t.text_dim)?;
    rule(HEADER_H - 5.0);
    rule(FOOTER_Y);
    let footer = |text: &str| p.text(text, PAD + 6.0, FOOTER_Y + 11.0, ROW, 220.0, t.text);
    let note = || -> Result<()> {
        if s.note.is_empty() {
            return Ok(());
        }
        let (w, _) = p.measure(&s.note, SMALL)?;
        let w = w.min(130.0);
        p.text(
            &s.note,
            K::OPEN_WIDTH - PAD - 6.0 - w,
            FOOTER_Y + 13.0,
            SMALL,
            130.0,
            t.accent,
        )
    };

    if page == Page::Notifications {
        p.text("Notifications", 42.0, 17.0, HEAD, 180.0, t.text)?;
        match &s.notices {
            NoticeList::Loading => message("Reading notifications\u{2026}")?,
            NoticeList::Unavailable => message("Notifications can't be read right now")?,
            NoticeList::NoAccess => {
                message("Notification access is off for this app.")?;
                return footer("Open notification settings\u{2026}");
            }
            NoticeList::Rows(rows, _) if rows.is_empty() => message("No notifications")?,
            NoticeList::Rows(rows, total) => {
                // "Clear all": a pill, well inside the rounded corner.
                let (cx, cy, cw, ch) = CLEAR;
                p.fill_round_rect(cx, cy, cw, ch, ch * 0.5, t.text.with_alpha(0.09));
                let label = TextStyle {
                    weight: 600,
                    ..SMALL
                };
                let (w, h) = p.measure("Clear all", label)?;
                p.text(
                    "Clear all",
                    cx + (cw - w) * 0.5,
                    cy + (ch - h) * 0.5,
                    label,
                    f32::INFINITY,
                    t.text,
                )?;
                for (i, n) in rows.iter().take(MAX_NOTICES).enumerate() {
                    let y = HEADER_H + NOTICE_H * i as f32;
                    let card_w = K::OPEN_WIDTH - PAD * 2.0;
                    p.fill_round_rect(
                        PAD,
                        y + 4.0,
                        card_w,
                        NOTICE_H - 8.0,
                        18.0,
                        t.text.with_alpha(0.06),
                    );
                    // The app's own icon; without one, its initial.
                    let (ix, iy) = (PAD + 14.0, y + (NOTICE_H - NOTICE_ICON) * 0.5);
                    let drawn = n.icon.as_ref().is_some_and(|icon| match icon {
                        IconImage::Encoded(bytes) => p.image(bytes, ix, iy, NOTICE_ICON),
                        IconImage::Pixels(w, h, bgra) => {
                            p.pixels(*w, *h, bgra, ix, iy, NOTICE_ICON)
                        }
                    });
                    if !drawn {
                        p.fill_round_rect(
                            ix,
                            iy,
                            NOTICE_ICON,
                            NOTICE_ICON,
                            9.0,
                            t.accent.with_alpha(0.18),
                        );
                        let initial: String = n
                            .app
                            .chars()
                            .find(|c| c.is_alphanumeric())
                            .map(|c| c.to_uppercase().collect())
                            .unwrap_or_default();
                        if initial.is_empty() {
                            p.icon(
                                glyph::BELL,
                                ix + NOTICE_ICON * 0.5,
                                iy + NOTICE_ICON * 0.5,
                                15.0,
                                t.accent,
                            )?;
                        } else {
                            let (w, h) = p.measure(&initial, HEAD)?;
                            p.text(
                                &initial,
                                ix + (NOTICE_ICON - w) * 0.5,
                                iy + (NOTICE_ICON - h) * 0.5,
                                HEAD,
                                f32::INFINITY,
                                t.accent,
                            )?;
                        }
                    }
                    // Title and age share the first line; the text is below.
                    let tx = ix + NOTICE_ICON + 12.0;
                    let right = PAD + card_w - 14.0;
                    let (aw, _) = p.measure(&n.age, SMALL)?;
                    p.text(
                        &n.age,
                        right - aw,
                        y + 15.0,
                        SMALL,
                        f32::INFINITY,
                        t.text_dim,
                    )?;
                    let (title, body) = match (n.title.is_empty(), n.body.is_empty()) {
                        (false, false) => (n.title.as_str(), n.body.as_str()),
                        (false, true) => (n.title.as_str(), n.app.as_str()),
                        (true, false) => (n.app.as_str(), n.body.as_str()),
                        (true, true) => (n.app.as_str(), ""),
                    };
                    let title_style = TextStyle { weight: 600, ..ROW };
                    p.text(
                        title,
                        tx,
                        y + 14.0,
                        title_style,
                        right - aw - 10.0 - tx,
                        t.text,
                    )?;
                    p.text(body, tx, y + 36.0, SMALL, right - 26.0 - tx, t.text_dim)?;
                    p.icon(glyph::CLOSE, right - 7.0, y + 45.0, 8.0, t.text_dim)?;
                }
                if *total > MAX_NOTICES {
                    // Where the list is scrolled to: a thumb, and a count.
                    let (track_y, track_h) = (HEADER_H + 6.0, NOTICE_H * MAX_NOTICES as f32 - 12.0);
                    let thumb_h = (track_h * MAX_NOTICES as f32 / *total as f32).max(24.0);
                    let most = (*total - MAX_NOTICES) as f32;
                    let at = (s.notice_scroll as f32 / most).clamp(0.0, 1.0);
                    p.fill_round_rect(
                        K::OPEN_WIDTH - 7.0,
                        track_y + (track_h - thumb_h) * at,
                        3.0,
                        thumb_h,
                        1.5,
                        t.text.with_alpha(0.22),
                    );
                    let first = s.notice_scroll.min(*total - 1) + 1;
                    let last = (s.notice_scroll + MAX_NOTICES).min(*total);
                    let more = format!("{first}\u{2013}{last} of {total}");
                    let (w, _) = p.measure(&more, SMALL)?;
                    p.text(
                        &more,
                        K::OPEN_WIDTH - PAD - 6.0 - w,
                        FOOTER_Y + 13.0,
                        SMALL,
                        f32::INFINITY,
                        t.text_dim,
                    )?;
                }
            }
        }
        return footer("Notification settings\u{2026}");
    }

    if matches!(page, Page::Output | Page::Input) {
        let (title, rows, none) = if page == Page::Output {
            ("Output", &s.sound.outputs, "No output device")
        } else {
            ("Microphone", &s.sound.inputs, "No microphone")
        };
        p.text(title, 42.0, 17.0, HEAD, 200.0, t.text)?;
        if rows.is_empty() {
            message(none)?;
        }
        for (i, (name, default)) in rows.iter().take(MAX_ROWS).enumerate() {
            let y = HEADER_H + ROW_H * i as f32;
            let (_, th) = p.measure(name, ROW)?;
            let ink = if *default { t.text } else { t.text_dim };
            p.text(
                name,
                PAD + 6.0,
                y + (ROW_H - th) * 0.5,
                ROW,
                wide - 30.0,
                ink,
            )?;
            if *default {
                p.icon(
                    glyph::CHECK,
                    K::OPEN_WIDTH - PAD - 16.0,
                    y + ROW_H * 0.5,
                    11.0,
                    t.accent,
                )?;
            }
        }
        note()?;
        return footer("Sound settings\u{2026}");
    }
    if page == Page::Apps {
        p.text("Background apps", 42.0, 17.0, HEAD, 220.0, t.text)?;
        if s.apps.is_empty() {
            message("Nothing is running in the background")?;
        }
        for (i, app) in s.apps.iter().take(MAX_ROWS).enumerate() {
            let cy = HEADER_H + ROW_H * (i as f32 + 0.5);
            let (ix, iy) = (PAD + 6.0, cy - 10.0);
            let drawn = match &app.icon {
                Some(IconImage::Encoded(bytes)) => p.image(bytes, ix, iy, 20.0),
                Some(IconImage::Pixels(w, h, bgra)) => p.pixels(*w, *h, bgra, ix, iy, 20.0),
                None => false,
            };
            if !drawn {
                p.fill_round_rect(ix, iy, 20.0, 20.0, 6.0, t.text.with_alpha(0.12));
            }
            let (_, th) = p.measure(&app.name, ROW)?;
            p.text(
                &app.name,
                PAD + 36.0,
                cy - th * 0.5,
                ROW,
                wide - 140.0,
                t.text,
            )?;
            // The "more" button at the right opens the row's menu.
            let bx = K::OPEN_WIDTH - PAD - MORE_W * 0.5;
            for dx in [-5.0, 0.0, 5.0] {
                p.fill_round_rect(bx + dx - 1.5, cy - 1.5, 3.0, 3.0, 1.5, t.text_dim);
            }
        }
        // The open row menu, over the rows.
        if let Some(row) = s.apps_armed.filter(|r| *r < s.apps.len().min(MAX_ROWS)) {
            let (mx, my, mw, mh) = app_menu_rect(row);
            p.fill_round_rect(mx - 1.0, my - 1.0, mw + 2.0, mh + 2.0, 13.0, t.edge);
            p.fill_round_rect(mx, my, mw, mh, 12.0, t.chip);
            for (k, label) in APP_MENU.iter().enumerate() {
                let iy = my + MENU_PAD + MENU_ITEM_H * k as f32;
                if s.apps_menu_hot == Some(k) {
                    p.fill_round_rect(
                        mx + 4.0,
                        iy + 1.0,
                        mw - 8.0,
                        MENU_ITEM_H - 2.0,
                        8.0,
                        t.text.with_alpha(0.10),
                    );
                }
                let ink = if k == 2 {
                    crate::theme::Rgba::rgb(0xFF6B6B)
                } else {
                    t.text
                };
                let (_, th) = p.measure(label, ROW)?;
                p.text(
                    label,
                    mx + 14.0,
                    iy + (MENU_ITEM_H - th) * 0.5,
                    ROW,
                    mw - 28.0,
                    ink,
                )?;
            }
        }
        note()?;
        return footer("Task Manager\u{2026}");
    }
    if page == Page::WifiKey {
        let k = &s.key;
        p.text("Enter password", 42.0, 17.0, HEAD, 220.0, t.text)?;
        let cy = HEADER_H + 26.0;
        signal_bars(p, PAD + 10.0, cy, k.signal, t);
        p.text(&k.name, PAD + 38.0, cy - 9.5, ROW, wide - 40.0, t.text)?;
        let (fx, fy, fw, fh) = KEY_FIELD;
        p.fill_round_rect(fx, fy, fw, fh, 12.0, t.text.with_alpha(0.08));
        p.stroke_round_rect(fx, fy, fw, fh, 12.0, 1.5, t.accent.with_alpha(0.85));
        let mid = fy + fh * 0.5;
        let room = fw - KEY_SHOW_W - 26.0;
        let left = fx + 14.0;
        // Where the typing mark stands: after what is typed.
        let mut caret = left;
        if k.typed == 0 {
            p.text("Password", left + 6.0, mid - 9.5, ROW, room, t.text_dim)?;
        } else if let Some(text) = &k.shown {
            // The end of a long password stays in view.
            let mut tail = text.as_str();
            let mut width = p.measure(tail, ROW)?.0;
            while width > room && !tail.is_empty() {
                let cut = tail.chars().next().map_or(1, char::len_utf8);
                tail = &tail[cut..];
                width = p.measure(tail, ROW)?.0;
            }
            p.text(tail, left, mid - 9.5, ROW, f32::INFINITY, t.text)?;
            caret = left + width + 2.0;
        } else {
            let step = 10.0;
            let fit = ((room / step) as usize).max(1);
            let dots = k.typed.min(fit);
            for i in 0..dots {
                p.fill_circle(left + 4.0 + step * i as f32, mid, 3.2, t.text);
            }
            caret = left + step * dots as f32 + 2.0;
        }
        if !k.busy {
            p.fill_round_rect(caret, mid - 9.0, 1.5, 18.0, 0.75, t.accent);
        }
        let word = if k.shown.is_some() { "Hide" } else { "Show" };
        let (tw, th) = p.measure(word, SMALL)?;
        p.text(
            word,
            fx + fw - KEY_SHOW_W + (KEY_SHOW_W - 5.0 - tw) * 0.5,
            mid - th * 0.5,
            SMALL,
            f32::INFINITY,
            t.text_dim,
        )?;
        // One line under the field: what is going on, or what went wrong.
        let (line, ink) = if k.busy {
            ("Connecting\u{2026}", t.accent)
        } else if !k.error.is_empty() {
            (k.error.as_str(), crate::theme::Rgba::rgb(0xFF6B6B))
        } else {
            ("Press Enter to connect, Esc to go back", t.text_dim)
        };
        p.text(line, fx + 6.0, fy + fh + 10.0, SMALL, fw - 12.0, ink)?;
        let buttons = [
            ("Cancel", PAD, t.text.with_alpha(0.12), t.text),
            (
                "Connect",
                PAD + KEY_BTN_W + 8.0,
                t.accent
                    .with_alpha(if k.ready && !k.busy { 0.85 } else { 0.25 }),
                t.text
                    .with_alpha(if k.ready && !k.busy { 1.0 } else { 0.55 }),
            ),
        ];
        for (label, x, fill, ink) in buttons {
            p.fill_round_rect(x, KEY_BTN_Y, KEY_BTN_W, KEY_BTN_H, KEY_BTN_H * 0.5, fill);
            let (tw, th) = p.measure(label, ROW)?;
            p.text(
                label,
                x + (KEY_BTN_W - tw) * 0.5,
                KEY_BTN_Y + (KEY_BTN_H - th) * 0.5,
                ROW,
                f32::INFINITY,
                ink,
            )?;
        }
        return footer("Wi-Fi settings\u{2026}");
    }
    let wifi = page == Page::Wifi;
    let (title, toggle) = if wifi {
        ("Wi-Fi", s.wifi)
    } else {
        ("Bluetooth", s.bluetooth)
    };
    p.text(title, 42.0, 17.0, HEAD, 160.0, t.text)?;
    // On / off switch.
    let on = toggle == Toggle::On;
    let track = if on {
        t.accent
    } else {
        t.text.with_alpha(0.18)
    };
    p.fill_round_rect(SWITCH_X, 17.0, SWITCH_W, 22.0, 11.0, track);
    let knob = if on {
        SWITCH_X + SWITCH_W - 11.0
    } else {
        SWITCH_X + 11.0
    };
    p.fill_circle(knob, 28.0, 8.0, if on { t.surface } else { t.text });

    let mut foot = if wifi {
        "Wi-Fi settings\u{2026}"
    } else {
        "Bluetooth settings\u{2026}"
    };
    if toggle != Toggle::On {
        message(match (wifi, toggle) {
            (_, Toggle::Unavailable) => "Not available on this PC",
            (true, _) => "Wi-Fi is off",
            (false, _) => "Bluetooth is off",
        })?;
    } else if wifi {
        match &s.networks {
            NetworkList::Loading => message("Looking for networks\u{2026}")?,
            NetworkList::Unavailable => message("Networks can't be listed right now")?,
            NetworkList::NeedsLocation => {
                message("Windows only lists networks for apps")?;
                p.text(
                    "allowed to use location.",
                    PAD + 6.0,
                    HEADER_H + 29.0,
                    ROW,
                    wide,
                    t.text_dim,
                )?;
                foot = "Open location settings\u{2026}";
            }
            NetworkList::Rows(rows) if rows.is_empty() => message("No networks found")?,
            NetworkList::Rows(rows) => {
                // The first rows are what Windows already knew: say so
                // while the fresh look is still running.
                if s.wifi_limited && rows.len() + 1 < MAX_ROWS {
                    let y = HEADER_H + ROW_H * rows.len() as f32 + 10.0;
                    p.text(
                        "Saved networks only. To see what is in range,",
                        PAD + 12.0,
                        y,
                        SMALL,
                        wide,
                        t.text_dim,
                    )?;
                    p.text(
                        "let Crest Island use location in Windows.",
                        PAD + 12.0,
                        y + 16.0,
                        SMALL,
                        wide,
                        t.text_dim,
                    )?;
                    foot = "Open location settings\u{2026}";
                } else if s.wifi_searching && rows.len() < MAX_ROWS {
                    let y = HEADER_H + ROW_H * rows.len() as f32 + 10.0;
                    let text = "Looking for more networks\u{2026}";
                    p.text(text, PAD + 12.0, y, SMALL, 260.0, t.text_dim)?;
                }
                for (i, n) in rows.iter().take(MAX_ROWS).enumerate() {
                    let cy = HEADER_H + ROW_H * (i as f32 + 0.5);
                    if n.connected {
                        p.fill_round_rect(
                            PAD,
                            cy - 16.0,
                            K::OPEN_WIDTH - PAD * 2.0,
                            32.0,
                            11.0,
                            t.accent.with_alpha(0.14),
                        );
                    }
                    if s.wifi_limited {
                        // The signal is not known.
                        p.icon(glyph::WIFI, PAD + 19.0, cy, 13.0, t.text_dim)?;
                    } else {
                        signal_bars(p, PAD + 10.0, cy, n.signal, t);
                    }
                    let ink = if n.known || n.connected {
                        t.text
                    } else {
                        t.text.with_alpha(0.72)
                    };
                    let room = if n.connected || !n.busy.is_empty() {
                        140.0
                    } else {
                        80.0
                    };
                    p.text(&n.name, PAD + 38.0, cy - 9.5, ROW, wide - room, ink)?;
                    let right = K::OPEN_WIDTH - PAD - 16.0;
                    if !n.busy.is_empty() {
                        let (tw, th) = p.measure(n.busy, SMALL)?;
                        p.text(
                            n.busy,
                            K::OPEN_WIDTH - PAD - 10.0 - tw,
                            cy - th * 0.5,
                            SMALL,
                            f32::INFINITY,
                            t.accent,
                        )?;
                    } else if n.connected {
                        let (x, w, h) = DISCONNECT;
                        p.fill_round_rect(x, cy - h * 0.5, w, h, h * 0.5, t.text.with_alpha(0.12));
                        let (tw, th) = p.measure("Disconnect", SMALL)?;
                        p.text(
                            "Disconnect",
                            x + (w - tw) * 0.5,
                            cy - th * 0.5,
                            SMALL,
                            f32::INFINITY,
                            t.text,
                        )?;
                    } else if n.secured {
                        p.icon(glyph::LOCK, right, cy, 11.0, t.text_dim)?;
                    }
                }
            }
        }
    } else if s.devices.is_empty() {
        message("No paired devices")?;
    } else {
        for (i, d) in s.devices.iter().take(MAX_ROWS).enumerate() {
            let cy = HEADER_H + ROW_H * (i as f32 + 0.5);
            let ink = if d.connected { t.accent } else { t.text_dim };
            let alpha = if d.connected { 0.18 } else { 0.10 };
            p.fill_circle(PAD + 18.0, cy, 12.0, ink.with_alpha(alpha));
            p.icon(glyph::BLUETOOTH, PAD + 18.0, cy, 12.0, ink)?;
            p.text(&d.name, PAD + 38.0, cy - 9.5, ROW, wide - 120.0, t.text)?;
            if !d.busy.is_empty() {
                let (tw, th) = p.measure(d.busy, SMALL)?;
                p.text(
                    d.busy,
                    K::OPEN_WIDTH - PAD - 10.0 - tw,
                    cy - th * 0.5,
                    SMALL,
                    f32::INFINITY,
                    t.accent,
                )?;
                continue;
            }
            if d.audio {
                // The Wi-Fi list's pill, in the same place: an audio
                // device can be asked to connect or disconnect.
                let word = if d.connected { "Disconnect" } else { "Connect" };
                let (x, w, h) = DISCONNECT;
                let fill = if d.connected {
                    t.text.with_alpha(0.12)
                } else {
                    t.accent.with_alpha(0.22)
                };
                p.fill_round_rect(x, cy - h * 0.5, w, h, h * 0.5, fill);
                let (tw, th) = p.measure(word, SMALL)?;
                p.text(
                    word,
                    x + (w - tw) * 0.5,
                    cy - th * 0.5,
                    SMALL,
                    f32::INFINITY,
                    t.text,
                )?;
                continue;
            }
            let state = if d.connected {
                "Connected"
            } else {
                "Not connected"
            };
            let (w, _) = p.measure(state, SMALL)?;
            p.text(
                state,
                K::OPEN_WIDTH - PAD - 8.0 - w,
                cy - 8.0,
                SMALL,
                f32::INFINITY,
                ink,
            )?;
        }
    }
    footer(foot)?;
    note()
}

struct SliderVisuals {
    fill: SpriteVisual,
    value: f32,
}

pub struct ControlScene {
    c: Compositor,
    theme: Theme,
    scale: f32,
    root: ContainerVisual,
    /// Everything that fades and scales when the drop-down opens or closes.
    pop: ContainerVisual,
    /// Outline that reveals the drop-down, its full size, and the window x
    /// of the bar item it grows out of.
    reveal: windows::UI::Composition::CompositionRoundedRectangleGeometry,
    full: windows_numerics::Vector2,
    origin: f32,
    /// Place inside the window, and the way it last moved (-1 left, 1 right).
    shift: f32,
    slide: f32,
    /// Reduced motion and time scale, as last given to `show`.
    pace: (bool, f32),
    growing: bool,
    shown: bool,
    fade: ContainerVisual,
    layers: Layers,
    state: Rc<RefCell<ControlView>>,
    page: Rc<Cell<Page>>,
    main: ContainerVisual,
    list: ContainerVisual,
    tiles: Vec<(ContainerVisual, usize)>,
    pressed: Option<usize>,
    sliders: Vec<SliderVisuals>,
    card_layers: [usize; 2],
    media_layer: usize,
    seek_layer: usize,
    list_layer: usize,
    hover: windows::UI::Composition::ShapeVisual,
    hover_shape: windows::UI::Composition::CompositionRoundedRectangleGeometry,
    hovered: Option<ControlHit>,
    /// The highlight is showing somewhere (so the next move glides).
    hover_lit: bool,
    /// The name of the round tile under the pointer, shown just above it.
    tip: ContainerVisual,
    tip_text: Rc<Cell<&'static str>>,
    tip_layer: usize,
}

impl ControlScene {
    pub fn new(gfx: &Rc<Gfx>, motion: &Rc<Motion>, scale: f32, open: bool) -> Result<Self> {
        let c = motion.compositor().clone();
        let t = Theme::DARK;
        let size = v2(K::WINDOW_WIDTH, K::WINDOW_HEIGHT);
        let root = c.CreateContainerVisual()?;
        root.SetSize(size)?;
        root.SetScale(uniform_scale(scale))?;
        let fade = c.CreateContainerVisual()?;
        fade.SetSize(size)?;
        root.Children()?.InsertAtTop(&fade)?;
        let panel = c.CreateContainerVisual()?;
        panel.SetSize(size)?;
        fade.Children()?.InsertAtTop(&panel)?;
        // Hidden until shown.
        panel.SetOpacity(if open { 1.0 } else { 0.0 })?;
        // The drop-down is revealed by an outline that grows out of the bar
        // item above it. Only the outline moves: nothing inside is scaled.
        // A geometric clip, not a layer (see the note on `shade`).
        let reveal = c.CreateRoundedRectangleGeometry()?;
        let origin = size.x * 0.5;
        if open {
            reveal.SetSize(size)?;
            reveal.SetCornerRadius(v2(FULL_RADIUS, FULL_RADIUS))?;
        } else {
            reveal.SetOffset(v2(origin - SEED.0 * 0.5, K::TOP))?;
            reveal.SetSize(v2(SEED.0, SEED.1))?;
            reveal.SetCornerRadius(v2(SEED.1 * 0.5, SEED.1 * 0.5))?;
        }
        panel.SetClip(&c.CreateGeometricClipWithGeometry(&reveal)?)?;

        let clipped = c.CreateContainerVisual()?;
        clipped.SetSize(size)?;
        let content = Group::new(
            &c,
            &clipped,
            (K::RIGHT - K::OPEN_WIDTH * 0.5, K::TOP + 160.0),
            true,
        )?;
        let page_origin = v3(K::RIGHT - K::OPEN_WIDTH, K::TOP);
        let main = c.CreateContainerVisual()?;
        main.SetOffset(page_origin)?;
        content.visual.Children()?.InsertAtTop(&main)?;
        let list = c.CreateContainerVisual()?;
        list.SetOffset(v3(K::RIGHT - K::OPEN_WIDTH + 18.0, K::TOP))?;
        list.SetOpacity(0.0)?;
        content.visual.Children()?.InsertAtTop(&list)?;
        // What is under the pointer is lit from behind, so text stays sharp.
        let hover = c.CreateShapeVisual()?;
        hover.SetOffset(page_origin)?;
        hover.SetSize(v2(K::OPEN_WIDTH, K::OPEN_HEIGHT))?;
        hover.SetOpacity(0.0)?;
        let hover_shape = c.CreateRoundedRectangleGeometry()?;
        let lit = c.CreateSpriteShapeWithGeometry(&hover_shape)?;
        lit.SetFillBrush(&c.CreateColorBrushWithColor(color(t.text.with_alpha(0.07)))?)?;
        hover.Shapes()?.Append(&lit)?;
        content.visual.Children()?.InsertAtBottom(&hover)?;
        let tip = c.CreateContainerVisual()?;
        let mut scene = Self {
            tip,
            tip_text: Rc::new(Cell::new("")),
            tip_layer: 0,
            hover,
            hover_shape,
            hovered: None,
            hover_lit: false,
            layers: Layers::new(gfx, &c, scale),
            c,
            theme: t,
            scale,
            root,
            fade,
            pop: panel.clone(),
            reveal,
            full: size,
            origin,
            shift: 0.0,
            slide: 1.0,
            pace: (false, 1.0),
            growing: open,
            shown: open,
            state: Rc::new(RefCell::new(ControlView::default())),
            page: Rc::new(Cell::new(Page::Main)),
            main,
            list,
            tiles: Vec::new(),
            pressed: None,
            sliders: Vec::new(),
            card_layers: [0, 0],
            media_layer: 0,
            seek_layer: 0,
            list_layer: 0,
        };

        // Glass: the blur and the veil, cut to the outline, with no shadow
        // and no edge line (the look of the dock). Solid otherwise.
        if crate::glass::enabled() {
            let glass = crate::glass::body(&scene.c, size, &scene.geometry(0.0)?)?;
            panel.Children()?.InsertAtTop(&glass)?;
        } else {
            let body = scene.c.CreateShapeVisual()?;
            body.SetSize(size)?;
            let shape = scene
                .c
                .CreateSpriteShapeWithGeometry(&scene.geometry(0.0)?)?;
            shape.SetFillBrush(&scene.c.CreateColorBrushWithColor(color(t.surface))?)?;
            body.Shapes()?.Append(&shape)?;
            // Soft shadow: stacked, slightly larger outlines, each very faint.
            // Plain shapes only. A LayerVisual with a DropShadow misdrew over
            // another composition-hosted window whenever something inside the
            // drop-down animated (see-through body, then black patches; seen on
            // screen).
            let shade = scene.c.CreateShapeVisual()?;
            shade.SetSize(size)?;
            shade.SetOffset(Vector3 {
                x: 0.0,
                y: 5.0,
                z: 0.0,
            })?;
            const RINGS: u8 = 8;
            for ring in (1..=RINGS).rev() {
                let outline = scene
                    .c
                    .CreateSpriteShapeWithGeometry(&scene.geometry(-2.0 * f32::from(ring))?)?;
                outline.SetFillBrush(&scene.c.CreateColorBrushWithColor(Color {
                    A: (255.0 * t.shadow_opacity / f32::from(RINGS) * 0.9) as u8,
                    R: 0,
                    G: 0,
                    B: 0,
                })?)?;
                shade.Shapes()?.Append(&outline)?;
            }
            panel.Children()?.InsertAtTop(&shade)?;
            panel.Children()?.InsertAtTop(&body)?;

            let edge = scene.c.CreateShapeVisual()?;
            edge.SetSize(size)?;
            let stroke = scene
                .c
                .CreateSpriteShapeWithGeometry(&scene.geometry(0.5)?)?;
            stroke.SetStrokeBrush(&scene.c.CreateColorBrushWithColor(color(t.edge))?)?;
            stroke.SetStrokeThickness(1.0)?;
            edge.Shapes()?.Append(&stroke)?;
            panel.Children()?.InsertAtTop(&edge)?;
        }

        clipped.SetClip(
            &scene
                .c
                .CreateGeometricClipWithGeometry(&scene.geometry(0.0)?)?,
        )?;
        panel.Children()?.InsertAtTop(&clipped)?;
        scene.build_main()?;
        let (state, page) = (scene.state.clone(), scene.page.clone());
        let list = scene.list.clone();
        scene.list_layer = scene.layers.add(
            &list,
            0.0,
            0.0,
            K::OPEN_WIDTH,
            K::OPEN_HEIGHT,
            move |p| match page.get() {
                Page::Main => Ok(()),
                shown => draw_list(p, shown, &state.borrow(), t),
            },
        )?;
        Ok(scene)
    }

    pub fn root(&self) -> Result<Visual> {
        self.root.cast()
    }

    /// The outline, shrunk by `inset` on every side. Its right edge is fixed;
    /// width grows to the left.
    /// The drop-down's outline at full size, `inset` DIPs inside it.
    fn geometry(&self, inset: f32) -> Result<CompositionRoundedRectangleGeometry> {
        let g = self.c.CreateRoundedRectangleGeometry()?;
        let (d, r) = (inset * 2.0, K::RADIUS - inset);
        g.SetSize(v2(K::OPEN_WIDTH - d, K::OPEN_HEIGHT - d))?;
        g.SetCornerRadius(v2(r, r))?;
        g.SetOffset(v2(K::RIGHT - K::OPEN_WIDTH + inset, K::TOP + inset))?;
        Ok(g)
    }

    fn build_main(&mut self) -> Result<()> {
        let t = self.theme;
        let a = self.main.clone();

        // --- tiles and round buttons
        for i in 0..TILES {
            let (x, y, w, tall) = slot(i);
            let holder = self.c.CreateContainerVisual()?;
            holder.SetSize(v2(w, tall))?;
            holder.SetOffset(v3(x, y))?;
            holder.SetCenterPoint(v3(w * 0.5, tall * 0.5))?;
            a.Children()?.InsertAtTop(&holder)?;
            let state = self.state.clone();
            let layer = self.layers.add(&holder, 0.0, 0.0, w, tall, move |p| {
                let s = state.borrow();
                match i {
                    WIFI => tile(p, glyph::WIFI, "Wi-Fi", &s.wifi_line, s.wifi, t),
                    BLUETOOTH => tile(
                        p,
                        glyph::BLUETOOTH,
                        "Bluetooth",
                        &s.bluetooth_line,
                        s.bluetooth,
                        t,
                    ),
                    _ => cell(p, tile_hit(i), &s, t),
                }
            })?;
            self.tiles.push((holder, layer));
        }

        // --- media tile
        let state = self.state.clone();
        self.media_layer = self.layers.add(&a, RIGHT_X, PAD, COL, MEDIA_H, move |p| {
            let s = state.borrow();
            plate(p, COL, MEDIA_H, 26.0, t);
            let (ax, ay) = ART_AT;
            let cover = s.media.as_ref().and_then(|m| m.art.as_ref());
            let drawn = cover
                .is_some_and(|(side, bgra)| p.pixels_round(*side, *side, bgra, ax, ay, ART, 9.0));
            if !drawn {
                p.fill_round_rect(ax, ay, ART, ART, 9.0, t.accent.with_alpha(0.18));
                p.icon(glyph::MUSIC, ax + ART * 0.5, ay + ART * 0.5, 16.0, t.accent)?;
            }
            let wide = COL - 28.0;
            let (playing, can) = match &s.media {
                Some(m) => {
                    p.text(m.short(), 14.0, 53.0, NAME, wide, t.text)?;
                    p.text(&m.artist, 14.0, 70.0, SMALL, wide, t.text_dim)?;
                    (m.playing, [m.can_previous, m.can_toggle, m.can_next])
                }
                None => {
                    p.text("Not playing", 14.0, 53.0, NAME, wide, t.text_dim)?;
                    (false, [false; 3])
                }
            };
            let icons = [
                glyph::PREVIOUS,
                if playing { glyph::PAUSE } else { glyph::PLAY },
                glyph::NEXT,
            ];
            for (i, (icon, on)) in icons.into_iter().zip(can).enumerate() {
                let x = COL * 0.5 + (i as f32 - 1.0) * MEDIA_BUTTON_DX;
                let ink = if on { t.text } else { t.text.with_alpha(0.28) };
                let size = if i == 1 { 20.0 } else { 15.0 };
                p.icon(icon, x, MEDIA_BUTTON_Y, size, ink)?;
            }
            Ok(())
        })?;

        // --- how far along the media is: a layer of its own, so the second's
        // tick redraws a thin strip and not the tile with its picture.
        let state = self.state.clone();
        self.seek_layer = self.layers.add(
            &a,
            RIGHT_X + SEEK_X,
            PAD + SEEK_Y - SEEK_H * 0.5,
            SEEK_W,
            SEEK_H,
            move |p| {
                let s = state.borrow();
                let Some(m) = &s.media else { return Ok(()) };
                let Some(part) = seek_part(m.timeline) else {
                    return Ok(());
                };
                let y = SEEK_H * 0.5 - 1.5;
                p.fill_round_rect(0.0, y, SEEK_W, 3.0, 1.5, t.text.with_alpha(0.16));
                let done = (SEEK_W * part).max(3.0);
                p.fill_round_rect(0.0, y, done, 3.0, 1.5, t.text.with_alpha(0.9));
                if m.can_seek {
                    // A grip, only where the line can be pressed.
                    let x = (SEEK_W * part).clamp(3.5, SEEK_W - 3.5);
                    p.fill_round_rect(x - 3.5, SEEK_H * 0.5 - 3.5, 7.0, 7.0, 3.5, t.text);
                }
                Ok(())
            },
        )?;

        // --- Display and Sound cards
        for (i, y) in CARD_Y.into_iter().enumerate() {
            let state = self.state.clone();
            self.card_layers[i] = self.layers.add(&a, PAD, y, CARD_W, CARD_H, move |p| {
                let s = state.borrow();
                plate(p, CARD_W, CARD_H, 22.0, t);
                let (label, live) = if i == 0 {
                    ("Display", s.brightness.is_some())
                } else {
                    ("Sound", s.volume.is_some())
                };
                p.text(label, 18.0, 10.0, NAME, 120.0, t.text)?;
                let ink = if live {
                    t.text
                } else {
                    t.text_dim.with_alpha(0.5)
                };
                let cy = TRACK_DY + TRACK_H * 0.5;
                let right_text = |text: &str, ink| -> Result<()> {
                    let (w, _) = p.measure(text, SMALL)?;
                    let w = w.min(200.0);
                    p.text(text, CARD_W - 18.0 - w, 12.0, SMALL, 200.0, ink)
                };
                if i == 0 {
                    p.icon(glyph::BRIGHTNESS, 24.0, cy, 12.0, ink)?;
                    p.icon(glyph::BRIGHTNESS, CARD_W - 24.0, cy, 17.0, ink)?;
                    if !live {
                        right_text("Not adjustable on this display", t.text_dim)?;
                    } else if !s.note.is_empty() {
                        right_text(&s.note, t.accent)?;
                    }
                } else {
                    let muted = !matches!(s.volume, Some((_, false)));
                    let icon = if muted { glyph::MUTE } else { glyph::VOLUME };
                    p.icon(icon, 24.0, cy, 16.0, ink)?;
                    p.icon(glyph::VOLUME, CARD_W - 24.0, cy, 18.0, ink.with_alpha(0.55))?;
                    if matches!(s.volume, Some((_, true))) {
                        right_text("Muted", t.text_dim)?;
                    }
                }
                Ok(())
            })?;
            let track = self.c.CreateContainerVisual()?;
            track.SetSize(v2(TRACK_W, TRACK_H))?;
            track.SetOffset(v3(TRACK_X, y + TRACK_DY))?;
            let clip = self.c.CreateRoundedRectangleGeometry()?;
            clip.SetSize(v2(TRACK_W, TRACK_H))?;
            clip.SetCornerRadius(v2(TRACK_H * 0.5, TRACK_H * 0.5))?;
            track.SetClip(&self.c.CreateGeometricClipWithGeometry(&clip)?)?;
            a.Children()?.InsertAtTop(&track)?;
            let back = self.c.CreateSpriteVisual()?;
            back.SetSize(v2(TRACK_W, TRACK_H))?;
            back.SetBrush(
                &self
                    .c
                    .CreateColorBrushWithColor(color(t.text.with_alpha(0.18)))?,
            )?;
            track.Children()?.InsertAtTop(&back)?;
            let fill = self.c.CreateSpriteVisual()?;
            fill.SetSize(v2(TRACK_W, TRACK_H))?;
            fill.SetBrush(&self.c.CreateColorBrushWithColor(color(t.text))?)?;
            fill.SetScale(Vector3 {
                x: 0.0,
                y: 1.0,
                z: 1.0,
            })?;
            track.Children()?.InsertAtTop(&fill)?;
            self.sliders.push(SliderVisuals { fill, value: 0.0 });
        }

        // --- the name of a round tile, shown over it while it is hovered
        self.tip.SetSize(v2(TIP.0, TIP.1))?;
        self.tip.SetOpacity(0.0)?;
        a.Children()?.InsertAtTop(&self.tip)?;
        let name = self.tip_text.clone();
        let holder = self.tip.clone();
        self.tip_layer = self.layers.add(&holder, 0.0, 0.0, TIP.0, TIP.1, move |p| {
            let text = name.get();
            let (w, h) = p.measure(text, SMALL)?;
            let wide = (w + 20.0).min(TIP.0);
            let x = (TIP.0 - wide) * 0.5;
            p.fill_round_rect(x, 0.0, wide, TIP.1, TIP.1 * 0.5, t.text.with_alpha(0.96));
            p.text(
                text,
                x + 10.0,
                (TIP.1 - h) * 0.5 - 0.5,
                SMALL,
                TIP.0,
                t.surface,
            )
        })?;
        Ok(())
    }

    /// Show new state. A slider named in `held` is being dragged and keeps
    /// the value the pointer gave it.
    pub fn set_state(
        &mut self,
        view: &ControlView,
        held: Option<Slider>,
        tuning: &Tuning,
    ) -> Result<()> {
        let before = self.state.replace(view.clone());
        // A change of state cross-fades; nothing snaps.
        let fade = if tuning.reduced_motion { 0.06 } else { 0.18 } * tuning.time_scale.max(0.01);
        if before.wifi != view.wifi || before.wifi_line != view.wifi_line {
            self.layers.redraw_fade(self.tiles[WIFI].1, fade)?;
        }
        if before.bluetooth != view.bluetooth || before.bluetooth_line != view.bluetooth_line {
            self.layers.redraw_fade(self.tiles[BLUETOOTH].1, fade)?;
        }
        let changed = [
            (before.mic != view.mic, ControlHit::Mic),
            (before.awake != view.awake, ControlHit::Awake),
            (
                before.quick.hotspot != view.quick.hotspot,
                ControlHit::Quick(Quick::Hotspot),
            ),
            (
                before.quick.saver != view.quick.saver,
                ControlHit::Quick(Quick::Saver),
            ),
        ];
        for (_, hit) in changed.into_iter().filter(|c| c.0) {
            if let Some(i) = hit.tile() {
                self.layers.redraw_fade(self.tiles[i].1, fade)?;
            }
        }
        let still = |m: &Option<crate::MediaView>| m.as_ref().map(crate::MediaView::still);
        if still(&before.media) != still(&view.media) {
            self.layers.redraw_fade(self.media_layer, fade)?;
        }
        let line = |m: &Option<crate::MediaView>| m.as_ref().map(|m| (m.timeline, m.can_seek));
        if line(&before.media) != line(&view.media) {
            // It moves every second: drawn at once, no cross-fade.
            self.layers.redraw_one(self.seek_layer)?;
        }
        if before.brightness.is_some() != view.brightness.is_some() || before.note != view.note {
            self.layers.redraw_fade(self.card_layers[0], fade)?;
        }
        if before.volume.map(|v| v.1) != view.volume.map(|v| v.1) {
            self.layers.redraw_fade(self.card_layers[1], fade)?;
        }
        if self.page.get() != Page::Main {
            // A level that is moving (a drag, or the volume keys) is drawn
            // at once; anything else that changed fades over.
            let names = |v: &ControlView| {
                (
                    v.sound.output.clone(),
                    v.sound.input.clone(),
                    v.sound.mic.map(|m| m.1),
                    v.sound.outputs.clone(),
                    v.sound.inputs.clone(),
                    v.sound
                        .apps
                        .iter()
                        .map(|a| (a.0.clone(), a.2))
                        .collect::<Vec<_>>(),
                )
            };
            let state = before.wifi != view.wifi
                || before.bluetooth != view.bluetooth
                || before.networks != view.networks
                || before.wifi_searching != view.wifi_searching
                || before.wifi_limited != view.wifi_limited
                || before.key != view.key
                || before.devices != view.devices
                || before.notices != view.notices
                || before.apps != view.apps
                || before.apps_armed != view.apps_armed
                || before.apps_menu_hot != view.apps_menu_hot
                || before.calendar != view.calendar
                || before.timer.state() != view.timer.state()
                || before.notice_scroll != view.notice_scroll
                || before.volume.map(|v| v.1) != view.volume.map(|v| v.1)
                || names(&before) != names(view)
                || before.mic != view.mic
                || before.battery != view.battery
                || before.battery_left.map(|s| s / 60) != view.battery_left.map(|s| s / 60)
                || before.power_armed != view.power_armed
                || before.quick != view.quick
                || before.note != view.note;
            // The timer's seconds tick like a level: no cross-fade.
            let level = before.volume != view.volume
                || before.sound != view.sound
                || before.timer != view.timer;
            if state {
                self.layers.redraw_fade(self.list_layer, fade)?;
            } else if level {
                self.layers.redraw_one(self.list_layer)?;
            }
        }
        if held != Some(Slider::Brightness) {
            let level = view.brightness.unwrap_or(0.0);
            self.set_slider(Slider::Brightness, level, true, tuning)?;
        }
        if held != Some(Slider::Volume) {
            let level = match view.volume {
                Some((level, false)) => level,
                _ => 0.0,
            };
            self.set_slider(Slider::Volume, level, true, tuning)?;
        }
        Ok(())
    }

    /// Switch between the main page and a list.
    pub fn set_page(&mut self, page: Page, tuning: &Tuning) -> Result<()> {
        let before = self.page.replace(page);
        if before == page {
            return Ok(());
        }
        // One list page to another (the drop-down is gliding to another bar
        // item): the new page comes in from the side it is travelling to.
        if self.shown && !tuning.reduced_motion && page != Page::Main && before != Page::Main {
            for property in ["Offset", "Opacity"] {
                co(&self.list)?.StopAnimation(&crate::anim::h(property))?;
            }
            self.list
                .SetOffset(v3(K::RIGHT - K::OPEN_WIDTH + 36.0 * self.slide, K::TOP))?;
            self.list.SetOpacity(0.0)?;
        }
        if page != Page::Main {
            self.layers.redraw_one(self.list_layer)?;
        }
        // While the drop-down is closed the page is simply set, so it opens
        // already on the right one.
        let time = if !self.shown {
            0.001
        } else if tuning.reduced_motion {
            0.08
        } else {
            0.22
        } * tuning.time_scale.max(0.001);
        let (main, list) = if page == Page::Main {
            (1.0, 0.0)
        } else {
            (0.0, 1.0)
        };
        // The pages slide a little as they trade places: the list comes in
        // from the right, the main page steps aside to the left.
        if !tuning.reduced_motion {
            let at = |dx: f32| v3(K::RIGHT - K::OPEN_WIDTH + dx, K::TOP);
            tween_vec3(
                &self.c,
                &co(&self.main)?,
                "Offset",
                at(-18.0 * list),
                time,
                0.0,
            )?;
            tween_vec3(
                &self.c,
                &co(&self.list)?,
                "Offset",
                at(18.0 * main),
                time,
                0.0,
            )?;
        }
        // The page that leaves goes quickly and first, so the two never sit
        // on top of each other half faded.
        // (Between two list pages nothing is leaving: no wait.)
        let between_lists = page != Page::Main && before != Page::Main;
        let (out, wait) = (time * 0.4, if between_lists { 0.0 } else { time * 0.3 });
        let (main_time, main_wait, list_time, list_wait) = if page == Page::Main {
            (time, wait, out, 0.0)
        } else {
            (out, 0.0, time, wait)
        };
        tween_scalar(
            &self.c,
            &co(&self.main)?,
            "Opacity",
            main,
            main_time,
            main_wait,
        )?;
        tween_scalar(
            &self.c,
            &co(&self.list)?,
            "Opacity",
            list,
            list_time,
            list_wait,
        )
    }

    /// Move a slider's fill. Dragging sets it directly; outside changes glide.
    pub fn set_slider(
        &mut self,
        slider: Slider,
        value: f32,
        glide: bool,
        tuning: &Tuning,
    ) -> Result<()> {
        let s = &mut self.sliders[slider as usize];
        let value = value.clamp(0.0, 1.0);
        if (s.value - value).abs() < 0.001 {
            return Ok(());
        }
        s.value = value;
        let to = Vector3 {
            x: value,
            y: 1.0,
            z: 1.0,
        };
        if glide && !tuning.reduced_motion {
            tween_vec3(
                &self.c,
                &co(&s.fill)?,
                "Scale",
                to,
                0.15 * tuning.time_scale,
                0.0,
            )
        } else {
            co(&s.fill)?.StopAnimation(&h("Scale"))?;
            s.fill.SetScale(to)
        }
    }

    /// Light up what the pointer is over (`None`: nothing).
    pub fn hover(&mut self, hit: Option<ControlHit>, tuning: &Tuning) -> Result<()> {
        if self.hovered == hit {
            return Ok(());
        }
        self.hovered = hit;
        let rows = {
            let s = self.state.borrow();
            match self.page.get() {
                Page::Main => 0,
                Page::Wifi => match &s.networks {
                    NetworkList::Rows(rows) if s.wifi == Toggle::On => rows.len().min(MAX_ROWS),
                    _ => 0,
                },
                Page::Bluetooth if s.bluetooth == Toggle::On => s.devices.len().min(MAX_ROWS),
                Page::Bluetooth => 0,
                Page::Notifications => match &s.notices {
                    NoticeList::Rows(rows, _) => rows.len().min(MAX_NOTICES),
                    _ => 0,
                },
                Page::Sound => s.sound.apps.len().min(MAX_APPS),
                Page::Output => s.sound.outputs.len().min(MAX_ROWS),
                Page::Input => s.sound.inputs.len().min(MAX_ROWS),
                Page::Apps => s.apps.len().min(MAX_ROWS),
                Page::Calendar | Page::Battery | Page::WifiKey | Page::Timer => 0,
            }
        };
        let rect = hit.and_then(|h| hover_rect(self.page.get(), h, rows));
        let time = if tuning.reduced_motion { 0.0 } else { 0.12 } * tuning.time_scale;
        // A round tile has no label: its name appears above it after a
        // moment, and goes at once.
        let named = (self.page.get() == Page::Main)
            .then_some(hit)
            .flatten()
            .and_then(|h| Some((round_name(h)?, h.tile()?)));
        let tip = co(&self.tip)?;
        match named {
            Some((name, i)) => {
                self.tip_text.set(name);
                self.layers.redraw_one(self.tip_layer)?;
                let (x, y, w, _) = slot(i);
                let left = (x + w * 0.5 - TIP.0 * 0.5).clamp(4.0, K::OPEN_WIDTH - TIP.0 - 4.0);
                tip.StopAnimation(&crate::anim::h("Opacity"))?;
                self.tip.SetOpacity(0.0)?;
                self.tip.SetOffset(v3(left, y - TIP.1 - 6.0))?;
                tween_scalar(
                    &self.c,
                    &tip,
                    "Opacity",
                    1.0,
                    time,
                    0.35 * tuning.time_scale,
                )?;
            }
            None => tween_scalar(&self.c, &tip, "Opacity", 0.0, time * 0.5, 0.0)?,
        }
        match rect {
            Some((x, y, w, h, r)) => {
                let g = co(&self.hover_shape)?;
                if self.hover_lit && !tuning.reduced_motion {
                    // Already lit: glide from the last item to this one.
                    let glide = 0.16 * tuning.time_scale;
                    tween_vec2(&self.c, &g, "Offset", v2(x, y), glide)?;
                    tween_vec2(&self.c, &g, "Size", v2(w, h), glide)?;
                    tween_vec2(&self.c, &g, "CornerRadius", v2(r, r), glide)?;
                } else {
                    for property in ["Offset", "Size", "CornerRadius"] {
                        g.StopAnimation(&crate::anim::h(property))?;
                    }
                    self.hover_shape.SetOffset(v2(x, y))?;
                    self.hover_shape.SetSize(v2(w, h))?;
                    self.hover_shape.SetCornerRadius(v2(r, r))?;
                }
                self.hover_lit = true;
                tween_scalar(&self.c, &co(&self.hover)?, "Opacity", 1.0, time, 0.0)
            }
            None => {
                self.hover_lit = false;
                tween_scalar(&self.c, &co(&self.hover)?, "Opacity", 0.0, time, 0.0)
            }
        }
    }

    /// Press feedback on a tile or round button (see [`ControlHit::tile`]).
    pub fn press(&mut self, tile: Option<usize>, tuning: &Tuning) -> Result<()> {
        if self.pressed == tile {
            return Ok(());
        }
        for (i, (holder, _)) in self.tiles.iter().enumerate() {
            let was = self.pressed == Some(i);
            let now = tile == Some(i);
            if was != now && !tuning.reduced_motion {
                // Down is quick; the release eases back a little slower.
                let (to, time) = if now {
                    (0.95, tuning.press)
                } else {
                    (1.0, tuning.press * 2.2)
                };
                tween_vec3(
                    &self.c,
                    &co(holder)?,
                    "Scale",
                    uniform_scale(to),
                    time * tuning.time_scale,
                    0.0,
                )?;
            }
        }
        self.pressed = tile;
        Ok(())
    }

    /// The whole drop-down arrives and leaves as one piece: a quick fade with
    /// a slight scale towards the bar. (Growing the outline from nothing cut
    /// through the content on the way in and left an empty box on the way
    /// out.)
    pub fn show(&mut self, open: bool, tuning: &Tuning) -> Result<()> {
        if self.shown == open {
            return Ok(());
        }
        self.shown = open;
        self.pace = (tuning.reduced_motion, tuning.time_scale);
        let ts = tuning.time_scale;
        let o = co(&self.pop)?;
        let g = co(&self.reveal)?;
        if tuning.reduced_motion {
            for property in ["Offset", "Size", "CornerRadius"] {
                g.StopAnimation(&crate::anim::h(property))?;
            }
            self.reveal.SetOffset(v2(0.0, 0.0))?;
            self.reveal.SetSize(self.full)?;
            self.reveal.SetCornerRadius(v2(FULL_RADIUS, FULL_RADIUS))?;
            let to = if open { 1.0 } else { 0.0 };
            return tween_scalar(&self.c, &o, "Opacity", to, Tuning::REDUCED_FADE * ts, 0.0);
        }
        let seed = (
            v2(self.origin - SEED.0 * 0.5, K::TOP),
            v2(SEED.0, SEED.1),
            v2(SEED.1 * 0.5, SEED.1 * 0.5),
        );
        if open {
            // Start from the opening under the bar item, whatever was left.
            for property in ["Offset", "Size", "CornerRadius"] {
                g.StopAnimation(&crate::anim::h(property))?;
            }
            if !self.growing {
                self.reveal.SetOffset(seed.0)?;
                self.reveal.SetSize(seed.1)?;
                self.reveal.SetCornerRadius(seed.2)?;
            }
            self.growing = true;
            // Quick on the way in, gentle on the way out, as the dock moves.
            let time = 0.24 * ts;
            tween_scalar(&self.c, &o, "Opacity", 1.0, 0.09 * ts, 0.0)?;
            tween_vec2(&self.c, &g, "Offset", v2(0.0, 0.0), time)?;
            tween_vec2(&self.c, &g, "Size", self.full, time)?;
            tween_vec2(
                &self.c,
                &g,
                "CornerRadius",
                v2(FULL_RADIUS, FULL_RADIUS),
                time,
            )
        } else {
            // Back into the bar item, fading over the last part.
            self.growing = false;
            let time = 0.24 * ts;
            tween_scalar(&self.c, &o, "Opacity", 0.0, 0.1 * ts, 0.12 * ts)?;
            tween_vec2(&self.c, &g, "Offset", seed.0, time)?;
            tween_vec2(&self.c, &g, "Size", seed.1, time)?;
            tween_vec2(&self.c, &g, "CornerRadius", seed.2, time)
        }
    }

    /// Where the drop-down sits inside its window, DIPs from the left. While
    /// it is showing it glides there; closed, it is simply put there.
    pub fn set_shift(&mut self, x: f32) -> Result<()> {
        let (reduced_motion, time_scale) = self.pace;
        if (x - self.shift).abs() < 0.01 {
            return Ok(());
        }
        self.slide = if x > self.shift { 1.0 } else { -1.0 };
        self.shift = x;
        let o = co(&self.fade)?;
        if self.shown && !reduced_motion {
            tween_vec3_curve(
                &self.c,
                &o,
                "Offset",
                v3(x, 0.0),
                0.26 * time_scale,
                // No overshoot: nothing on the dock bounces.
                (0.2, 0.9, 0.3, 1.0),
            )
        } else {
            o.StopAnimation(&crate::anim::h("Offset"))?;
            self.fade.SetOffset(v3(x, 0.0))
        }
    }

    /// The window x (DIPs) of the bar item the drop-down grows out of.
    pub fn set_pop_origin(&mut self, x: f32) {
        self.origin = x.clamp(SEED.0 * 0.5, self.full.x - SEED.0 * 0.5);
    }

    /// Reduced motion: fade out and back while the shape steps.
    pub fn blink(&self, fade: f32) -> Result<()> {
        blink(&self.c, &self.fade, fade)
    }

    pub fn set_scale(&mut self, scale: f32) -> Result<()> {
        if (scale - self.scale).abs() < 1e-3 {
            return Ok(());
        }
        self.scale = scale;
        self.root.SetScale(uniform_scale(scale))?;
        self.layers.set_scale(scale)
    }

    /// Draw every surface again (after graphics device loss).
    pub fn redraw(&self) -> Result<()> {
        self.layers.redraw()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(page: Page, x: f32, y: f32) -> Option<ControlHit> {
        hit(page, K::RIGHT - K::OPEN_WIDTH + x, K::TOP + y)
    }

    #[test]
    fn tile_icon_switches_and_name_opens_the_list() {
        let (y0, y1) = (ROW_Y[0] + 30.0, ROW_Y[1] + 30.0);
        assert_eq!(at(Page::Main, 40.0, y0), Some(ControlHit::WifiToggle));
        assert_eq!(at(Page::Main, 120.0, y0), Some(ControlHit::WifiList));
        assert_eq!(at(Page::Main, 40.0, y1), Some(ControlHit::BluetoothToggle));
        assert_eq!(at(Page::Main, 120.0, y1), Some(ControlHit::BluetoothList));
        assert_eq!(at(Page::Main, 4.0, 4.0), None);
    }

    #[test]
    fn every_tile_is_its_own_control() {
        for i in 2..TILES {
            let (x, y, w, h) = slot(i);
            let want = tile_hit(i);
            assert_eq!(at(Page::Main, x + w * 0.5, y + h * 0.5), Some(want));
            assert_eq!(want.tile(), Some(i));
        }
        // The round tiles end where the slider cards begin, inside the
        // drop-down, and the gaps between them belong to nothing.
        let (x, y, w, h) = slot(TILES - 1);
        assert!(y + h <= CARD_Y[0]);
        assert!(x + w <= K::OPEN_WIDTH - PAD + 0.01);
        let (x0, y0, w0, _) = slot(2 + PILLS.len());
        assert_eq!(at(Page::Main, x0 + w0 + 4.0, y0 + 10.0), None);
        assert_eq!(ControlHit::Mute.tile(), None);
        assert!(ControlHit::WifiList.tile().is_some());
    }

    #[test]
    fn round_tiles_have_names_and_pills_do_not() {
        // A round tile has no label, so its hover name is all that says
        // what it is; a pill already carries its name.
        let mut seen = Vec::new();
        for hit in ROUNDS {
            let name = round_name(hit).expect("every round tile needs a name");
            assert!(!name.is_empty() && !seen.contains(&name));
            seen.push(name);
        }
        for hit in PILLS {
            assert_eq!(round_name(hit), None);
        }
    }

    #[test]
    fn battery_page_areas() {
        let mid = MODE_Y + SEG_H * 0.5;
        for i in 0..3 {
            let x = PAD + i as f32 * (SEG_W + SEG_GAP) + SEG_W * 0.5;
            assert_eq!(at(Page::Battery, x, mid), Some(ControlHit::PowerMode(i)));
            assert_eq!(
                at(Page::Battery, x, POWER_Y + SEG_H * 0.5),
                Some(ControlHit::Power(i))
            );
        }
        // Between two pills there is nothing to press.
        assert_eq!(at(Page::Battery, PAD + SEG_W + SEG_GAP * 0.5, mid), None);
        for (i, y) in BATTERY_ROW_Y.into_iter().enumerate() {
            assert_eq!(at(Page::Battery, 100.0, y + 10.0), Some(ControlHit::Row(i)));
        }
    }

    #[test]
    fn the_progress_line_gives_the_part_pressed() {
        let at = |x: f32| {
            hit(
                Page::Main,
                K::RIGHT - K::OPEN_WIDTH + x,
                K::TOP + PAD + SEEK_Y,
            )
        };
        let left = RIGHT_X + SEEK_X;
        match at(left + SEEK_W * 0.25) {
            Some(ControlHit::Seek(v)) => assert!((v - 0.25).abs() < 0.01),
            other => panic!("expected the progress line, got {other:?}"),
        }
        assert_eq!(at(left - 2.0), Some(ControlHit::Seek(0.0)));
        assert_eq!(at(left + SEEK_W + 2.0), Some(ControlHit::Seek(1.0)));
        // It does not take the buttons' presses, nor they its.
        let mid = K::RIGHT - K::OPEN_WIDTH + RIGHT_X + COL * 0.5;
        assert_eq!(
            hit(Page::Main, mid, K::TOP + PAD + MEDIA_BUTTON_Y),
            Some(ControlHit::Media(1))
        );
        assert!(matches!(
            hit(Page::Main, mid, K::TOP + PAD + SEEK_Y),
            Some(ControlHit::Seek(_))
        ));
        assert_eq!(seek_part(Some((30.0, 120.0))), Some(0.25));
        assert_eq!(seek_part(Some((500.0, 120.0))), Some(1.0));
        assert_eq!(seek_part(Some((1.0, 0.0))), None);
        assert_eq!(seek_part(None), None);
    }

    #[test]
    fn timer_page_areas() {
        let at = |page, x: f32, y: f32| hit(page, K::RIGHT - K::OPEN_WIDTH + x, K::TOP + y);
        let mid = SEG_H * 0.5;
        for i in 0..6 {
            let x = PAD + (i % 3) as f32 * (SEG_W + SEG_GAP) + 10.0;
            assert_eq!(
                at(Page::Timer, x, TIMER_KEYS_Y[i / 3] + mid),
                Some(ControlHit::TimerKey(i))
            );
        }
        assert_eq!(
            at(Page::Timer, PAD + 10.0, WATCH_KEYS_Y + mid),
            Some(ControlHit::WatchKey(0))
        );
        assert_eq!(
            at(
                Page::Timer,
                PAD + WATCH_KEY_W + SEG_GAP + 10.0,
                WATCH_KEYS_Y + mid
            ),
            Some(ControlHit::WatchKey(1))
        );
        assert_eq!(at(Page::Timer, 30.0, 28.0), Some(ControlHit::Back));
        assert_eq!(at(Page::Timer, 100.0, TIMER_BAND_Y + 20.0), None);
        // On the calendar the pill is its own area inside the footer.
        assert_eq!(
            at(Page::Calendar, TIMER_PILL.0 + 20.0, TIMER_PILL.1 + 10.0),
            Some(ControlHit::TimerPage)
        );
        assert_eq!(
            at(Page::Calendar, 60.0, FOOTER_Y + 12.0),
            Some(ControlHit::Footer)
        );
        // Every button has a highlight where it is pressed.
        for h in [
            ControlHit::TimerKey(4),
            ControlHit::WatchKey(1),
            ControlHit::Back,
        ] {
            assert!(hover_rect(Page::Timer, h, 0).is_some());
        }
        let mut v = crate::TimerView::default();
        assert_eq!(timer_main(&v), ("Start", false));
        v.phase = island_core::timer::TimerPhase::Running;
        assert_eq!(timer_main(&v), ("Pause", true));
    }

    #[test]
    fn media_buttons_and_sliders() {
        let mid = RIGHT_X + COL * 0.5;
        let y = PAD + MEDIA_BUTTON_Y;
        assert_eq!(at(Page::Main, mid, y), Some(ControlHit::Media(1)));
        assert_eq!(
            at(Page::Main, mid - MEDIA_BUTTON_DX, y),
            Some(ControlHit::Media(0))
        );
        assert_eq!(
            at(Page::Main, mid + MEDIA_BUTTON_DX, y),
            Some(ControlHit::Media(2))
        );
        match at(Page::Main, TRACK_X + TRACK_W * 0.5, CARD_Y[0] + 40.0) {
            Some(ControlHit::Track(Slider::Brightness, v)) => assert!((v - 0.5).abs() < 0.01),
            other => panic!("{other:?}"),
        }
        assert!(matches!(
            at(Page::Main, TRACK_X + 1.0, CARD_Y[1] + 40.0),
            Some(ControlHit::Track(Slider::Volume, _))
        ));
        assert_eq!(
            at(Page::Main, PAD + 20.0, CARD_Y[1] + 40.0),
            Some(ControlHit::Mute)
        );
        assert_eq!(at(Page::Main, PAD + 20.0, CARD_Y[0] + 40.0), None);
    }

    #[test]
    fn list_page_areas() {
        assert_eq!(at(Page::Wifi, 30.0, 26.0), Some(ControlHit::Back));
        assert_eq!(
            at(Page::Wifi, SWITCH_X + 20.0, 26.0),
            Some(ControlHit::Switch)
        );
        assert_eq!(
            at(Page::Wifi, 100.0, HEADER_H + 5.0),
            Some(ControlHit::Row(0))
        );
        assert_eq!(
            at(Page::Bluetooth, 100.0, HEADER_H + ROW_H * 5.5),
            Some(ControlHit::Row(5))
        );
        assert_eq!(
            at(Page::Wifi, 100.0, FOOTER_Y + 10.0),
            Some(ControlHit::Footer)
        );
        // Main-page controls are not there on a list page.
        assert_ne!(at(Page::Wifi, 40.0, 40.0), Some(ControlHit::WifiToggle));
        // The password page: field, "Show", the two buttons, back, footer.
        let (fx, fy, fw, fh) = KEY_FIELD;
        let key = |x: f32, y: f32| at(Page::WifiKey, x, y);
        assert_eq!(key(fx + 30.0, fy + fh * 0.5), Some(ControlHit::Field));
        assert_eq!(key(fx + fw - 20.0, fy + fh * 0.5), Some(ControlHit::Reveal));
        assert_eq!(key(PAD + 20.0, KEY_BTN_Y + 10.0), Some(ControlHit::Cancel));
        assert_eq!(
            key(PAD + KEY_BTN_W + 30.0, KEY_BTN_Y + 10.0),
            Some(ControlHit::Join)
        );
        assert_eq!(key(30.0, 26.0), Some(ControlHit::Back));
        assert_eq!(key(100.0, FOOTER_Y + 10.0), Some(ControlHit::Footer));
        // No row and no switch there: a stray click does nothing.
        assert_eq!(key(100.0, KEY_BTN_Y + KEY_BTN_H + 40.0), None);
        assert_eq!(key(SWITCH_X + 20.0, 26.0), None);
    }

    #[test]
    fn notification_rows_and_their_close_marks() {
        let y = HEADER_H + NOTICE_H * 1.0 + 45.0;
        assert_eq!(at(Page::Notifications, 100.0, y), Some(ControlHit::Row(1)));
        assert_eq!(
            at(Page::Notifications, K::OPEN_WIDTH - PAD - 20.0, y),
            Some(ControlHit::Dismiss(1))
        );
        // The age sits above the close mark; that is still the row.
        assert_eq!(
            at(Page::Notifications, K::OPEN_WIDTH - PAD - 20.0, y - 30.0),
            Some(ControlHit::Row(1))
        );
        // The pill is inside the panel with room to spare.
        assert!(CLEAR.0 + CLEAR.2 <= K::OPEN_WIDTH - 20.0);
        assert_eq!(
            at(Page::Notifications, K::OPEN_WIDTH - 40.0, 26.0),
            Some(ControlHit::Switch),
            "Clear all"
        );
    }

    #[test]
    fn sound_and_battery_page_areas() {
        let left = K::RIGHT - K::OPEN_WIDTH;
        match hit(
            Page::Sound,
            left + TRACK_X + TRACK_W * 0.5,
            K::TOP + SOUND_TRACK_Y,
        ) {
            Some(ControlHit::Track(Slider::Volume, v)) => assert!((v - 0.5).abs() < 0.01),
            other => panic!("{other:?}"),
        }
        assert_eq!(
            at(Page::Sound, KNOB_ICON.0 + 10.0, SOUND_TRACK_Y),
            Some(ControlHit::Mute)
        );
        assert_eq!(
            at(Page::Sound, KNOB_ICON.0 + 10.0, MIC_TRACK_Y),
            Some(ControlHit::Mic)
        );
        match hit(
            Page::Sound,
            left + APP_TRACK_X + APP_TRACK_W * 0.25,
            K::TOP + APP_Y0 + APP_H * 2.5,
        ) {
            Some(ControlHit::Level(Knob::App(2), v)) => assert!((v - 0.25).abs() < 0.01),
            other => panic!("{other:?}"),
        }
        assert_eq!(
            at(Page::Sound, PAD + 20.0, APP_Y0 + APP_H * 0.5),
            Some(ControlHit::AppMute(0))
        );
        assert_eq!(at(Page::Battery, KNOB_ICON.0 + 10.0, SOUND_TRACK_Y), None);
        assert_eq!(at(Page::Battery, 20.0, 20.0), Some(ControlHit::Back));
        assert_eq!(
            at(Page::Sound, 100.0, FOOTER_Y + 10.0),
            Some(ControlHit::Footer)
        );
    }

    #[test]
    fn calendar_page_areas() {
        let y = CAL_MONTH_Y + 10.0;
        assert_eq!(
            at(Page::Calendar, CAL_NAV_X[0] + 10.0, y),
            Some(ControlHit::Month(-1))
        );
        assert_eq!(
            at(Page::Calendar, CAL_NAV_X[1] + 10.0, y),
            Some(ControlHit::Month(1))
        );
        assert_eq!(at(Page::Calendar, 100.0, 40.0), Some(ControlHit::Today));
        assert_eq!(at(Page::Calendar, 100.0, CAL_GRID_Y + 20.0), None);
        assert_eq!(
            at(Page::Calendar, 100.0, FOOTER_Y + 10.0),
            Some(ControlHit::Footer)
        );
    }

    #[test]
    fn slider_value_clamps_outside_the_track() {
        assert_eq!(slider_value(0.0), 0.0);
        assert_eq!(slider_value(10_000.0), 1.0);
    }

    #[test]
    fn ages_are_short() {
        use crate::content::age;
        assert_eq!(age(-5), "now");
        assert_eq!(age(59), "now");
        assert_eq!(age(60), "1m");
        assert_eq!(age(7200), "2h");
        assert_eq!(age(3 * 86_400 + 5), "3d");
    }
}
