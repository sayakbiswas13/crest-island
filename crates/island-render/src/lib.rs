//! Composition, drawing, motion and theme for Crest Island's top bar.
//!
//! Layering, reusable pieces first:
//! - [`host`]: one compositor, attachable to any number of Win32 windows.
//! - [`gfx`]: Direct2D / DirectWrite drawing into composition surfaces,
//!   including graphics device loss recovery.
//! - [`effects`]: Direct2D effect descriptions for composition effect brushes.
//! - [`anim`]: small helpers that start compositor-driven animations.
//! - [`motion`]: the spring-driven measurements every scene binds to.
//! - [`surface`]: drawn layers, content groups, the liquid outline.
//! - [`theme`]: colours and type.
//! - [`glass`]: the blurred, veiled surface of the bar and its drop-downs.
//! - [`content`]: the plain data the scenes display.
//! - [`bar`], [`panel`], [`control`]: the top bar strip, the media panel and
//!   the control center, built from the pieces above.

pub mod anim;
pub mod bar;
pub mod content;
pub mod control;
pub mod effects;
pub mod gfx;
pub mod glass;
pub mod host;
mod icons;
pub mod motion;
pub mod panel;
pub mod surface;
pub mod theme;

pub use bar::{BarScene, StatusItem};
pub use content::{AppRow, SoundView};
pub use content::{
    CalendarView, ControlView, DeviceRow, IconImage, KeyView, MediaView, NetworkList, NetworkRow,
    NoticeList, NoticeRow, TimerView, Toggle,
};
pub use control::{app_menu_hit, APP_MENU, POWER_ACTIONS, POWER_MODES, TIMER_ADDS};
pub use control::{ControlHit, ControlScene, Knob, Page, Quick, QuickView, Slider};
pub use gfx::Gfx;
pub use host::Composition;
pub use motion::Motion;
pub use panel::{PanelScene, BUTTON_COUNT};
