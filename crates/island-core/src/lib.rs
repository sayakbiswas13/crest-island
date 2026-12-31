//! Pure logic for Crest Island's top bar: spring maths, bar layout, hit testing and
//! interaction rules. No Windows dependency, no clocks, no threads: every
//! function takes the current time as an argument (seconds, `f64`).

pub mod calendar;
pub mod interaction;
pub mod layout;
pub mod motion;
pub mod spring;
pub mod timer;

pub use interaction::{ExpandTrigger, Interaction, InteractionEvent, InteractionOutput};
pub use layout::{
    bell_left, control_button_left, control_origin, hit_test_bar, hit_test_bar_right,
    hit_test_control, hit_test_panel, opens_calendar, opens_notifications, panel_origin,
    shows_second, target, target_for, target_view, Hit, Mode, Morph, Panel, View, PROP_COUNT,
    PROP_NAMES,
};
pub use motion::{MorphMirror, SpringCmd, Tuning};
pub use spring::{Spring, SpringParams};
pub use timer::{clock_text, Stopwatch, Timer, TimerPhase};
