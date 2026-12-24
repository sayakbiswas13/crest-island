//! Top bar layout: where the activity chips and the drop-down panel sit, the
//! resting shape for each presentation mode, and hit testing.
//!
//! All numbers are device-independent pixels on a 4 px grid.
//!
//! ```text
//! | mark | chip A [chip B] ............. battery  clock  [controls] |   <- bar, full monitor width
//!        | media panel      |                    | control center     |   <- separate windows below
//! ```

/// Fixed measurements of the bar.
pub mod bar {
    /// Bar height. The reserved strip of screen is exactly this tall.
    pub const HEIGHT: f32 = 32.0;
    /// Left edge of the Crest mark and right padding of the status cluster.
    pub const PADDING: f32 = 12.0;
    pub const MARK_SIZE: f32 = 16.0;
    /// Left edge of chip A.
    pub const CHIP_LEFT: f32 = 40.0;
    pub const CHIP_TOP: f32 = 4.0;
    pub const CHIP_HEIGHT: f32 = 24.0;
    pub const CHIP_RADIUS: f32 = 12.0;
    /// Gap between chip A and chip B once they have separated.
    pub const CHIP_GAP: f32 = 8.0;
    /// The control center button sits at the right end of the bar and is
    /// hittable from here to the monitor's right edge.
    pub const CONTROL_WIDTH: f32 = 32.0;
    /// From the right edge inwards: padding, the date and time, the control
    /// center button, the notification bell, then status icons.
    pub const EDGE_PAD: f32 = 12.0;
    pub const CLOCK_WIDTH: f32 = 124.0;
    pub const ITEM_GAP: f32 = 6.0;
    pub const BELL_WIDTH: f32 = 40.0;
}

/// Fixed measurements of the control center window, at the right of the bar.
pub mod control {
    pub const WINDOW_WIDTH: f32 = 416.0;
    pub const WINDOW_HEIGHT: f32 = 504.0;
    pub const MARGIN: f32 = 28.0;
    pub const TOP: f32 = 8.0;
    pub const RADIUS: f32 = 32.0;
    pub const OPEN_WIDTH: f32 = 360.0;
    pub const OPEN_HEIGHT: f32 = 468.0;
    /// Width while closed; it grows leftwards from its right edge.
    pub const CLOSED_WIDTH: f32 = 160.0;
    /// Right edge of the shape inside the window.
    pub const RIGHT: f32 = MARGIN + OPEN_WIDTH;
}

/// Fixed measurements of the drop-down panel window.
pub mod panel {
    /// The panel window never resizes; the panel shape animates inside it.
    pub const WINDOW_WIDTH: f32 = 440.0;
    pub const WINDOW_HEIGHT: f32 = 240.0;
    /// Transparent room around the shape for its shadow.
    pub const MARGIN: f32 = 28.0;
    /// Gap between the bottom of the bar and the top of the panel.
    pub const TOP: f32 = 8.0;
    pub const RADIUS: f32 = 20.0;
    pub const OPEN_WIDTH: f32 = 380.0;
    pub const OPEN_HEIGHT: f32 = 168.0;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Mode {
    /// Crest mark only.
    Idle,
    /// One activity chip: icon and live value.
    Compact,
    /// Two chips; the second separates from the first.
    Split,
    /// Chip A grows briefly to show an alert.
    Peek,
    /// Drop-down panel open under chip A.
    Expanded,
    /// Control center open at the right of the bar.
    Control,
}

impl Mode {
    pub const ALL: [Mode; 6] = [
        Mode::Idle,
        Mode::Compact,
        Mode::Split,
        Mode::Peek,
        Mode::Expanded,
        Mode::Control,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Mode::Idle => "Idle",
            Mode::Compact => "Compact",
            Mode::Split => "Split",
            Mode::Peek => "Peek",
            Mode::Expanded => "Panel",
            Mode::Control => "Controls",
        }
    }
}

pub const PROP_COUNT: usize = 7;
/// Compositor property names, in the order used by [`Morph::as_array`].
pub const PROP_NAMES: [&str; PROP_COUNT] = ["AW", "BO", "BW", "PW", "PH", "CW", "CH"];

/// Everything that moves, at one instant.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Morph {
    /// Chip A width (its left edge is fixed).
    pub aw: f32,
    /// Chip B left edge, as an offset from chip A's left edge. When the chips
    /// are not split, B sits hidden inside the right end of A.
    pub bo: f32,
    /// Chip B width.
    pub bw: f32,
    /// Panel width and height. Height 0 is closed.
    pub pw: f32,
    pub ph: f32,
    /// Control center width and height. Height 0 is closed.
    pub cw: f32,
    pub ch: f32,
}

impl Morph {
    pub fn as_array(&self) -> [f32; PROP_COUNT] {
        [
            self.aw, self.bo, self.bw, self.pw, self.ph, self.cw, self.ch,
        ]
    }

    pub fn from_array(a: [f32; PROP_COUNT]) -> Self {
        Self {
            aw: a[0],
            bo: a[1],
            bw: a[2],
            pw: a[3],
            ph: a[4],
            cw: a[5],
            ch: a[6],
        }
    }

    /// Visible area, used to decide whether a transition grows or shrinks.
    pub fn area(&self) -> f32 {
        let chips = self.aw + (self.bo + self.bw - self.aw).max(0.0);
        chips * bar::CHIP_HEIGHT + self.pw * self.ph + self.cw * self.ch
    }
}

const COMPACT_WIDTH: f32 = 196.0;
const PEEK_WIDTH: f32 = 280.0;
const SECOND_WIDTH: f32 = 84.0;

/// Chip B hidden inside the right end of a chip A of width `aw`.
fn tucked(aw: f32) -> (f32, f32) {
    if aw < 40.0 {
        (0.0, 0.0)
    } else {
        (aw - bar::CHIP_HEIGHT - 8.0, bar::CHIP_HEIGHT)
    }
}

/// Which drop-down is open.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Panel {
    #[default]
    None,
    /// The activity's panel, under chip A.
    Activity,
    /// The control center, at the right.
    Control,
}

/// What the bar is showing, independent of how it got there.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct View {
    /// Chip A (the main activity) is present.
    pub chip: bool,
    /// Chip A is grown to show a line of text.
    pub peek: bool,
    /// Chip B is out.
    pub second: bool,
    pub panel: Panel,
}

impl View {
    /// The view for `mode` shown over the resting mode `base`. An open
    /// drop-down keeps the chips of `base` underneath it.
    pub fn of(mode: Mode, base: Mode) -> Self {
        let under = |m: Mode| View {
            chip: m != Mode::Idle,
            second: m == Mode::Split,
            ..View::default()
        };
        match mode {
            Mode::Idle | Mode::Compact | Mode::Split => under(mode),
            Mode::Peek => View {
                chip: true,
                peek: true,
                second: base == Mode::Split,
                panel: Panel::None,
            },
            // The activity panel always has a chip to hang from.
            Mode::Expanded => View {
                chip: true,
                panel: Panel::Activity,
                ..under(base)
            },
            Mode::Control => View {
                panel: Panel::Control,
                ..under(base)
            },
        }
    }
}

/// Resting shape for a mode shown on its own.
pub fn target_for(mode: Mode) -> Morph {
    target(mode, Mode::Compact)
}

/// Resting shape for `mode` over `base`; see [`View::of`].
pub fn target(mode: Mode, base: Mode) -> Morph {
    target_view(View::of(mode, base))
}

/// Resting shape for a view.
pub fn target_view(v: View) -> Morph {
    let aw = if !v.chip {
        0.0
    } else if v.peek {
        PEEK_WIDTH
    } else {
        COMPACT_WIDTH
    };
    let (bo, bw) = if !v.second {
        tucked(aw)
    } else if aw > 0.0 {
        (aw + bar::CHIP_GAP, SECOND_WIDTH)
    } else {
        // No main activity: the second chip stands alone at the left.
        (0.0, SECOND_WIDTH)
    };
    let open = v.panel == Panel::Activity;
    let controls = v.panel == Panel::Control;
    Morph {
        aw,
        bo,
        bw,
        pw: if open {
            panel::OPEN_WIDTH
        } else {
            COMPACT_WIDTH
        },
        ph: if open { panel::OPEN_HEIGHT } else { 0.0 },
        cw: if controls {
            control::OPEN_WIDTH
        } else {
            control::CLOSED_WIDTH
        },
        ch: if controls { control::OPEN_HEIGHT } else { 0.0 },
    }
}

/// Whether the second chip is showing for `mode` over `base`.
pub fn shows_second(mode: Mode, base: Mode) -> bool {
    View::of(mode, base).second
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    Outside,
    /// Chip A.
    Main,
    /// Chip B.
    Bubble,
    /// The open drop-down panel.
    Panel,
    /// The control center button on the bar.
    Control,
    /// The open control center.
    ControlPanel,
}

fn in_rounded_rect(px: f32, py: f32, left: f32, top: f32, w: f32, h: f32, r: f32) -> bool {
    if w <= 0.0 || h <= 0.0 {
        return false;
    }
    let (right, bottom) = (left + w, top + h);
    if px < left || px >= right || py < top || py >= bottom {
        return false;
    }
    let r = r.min(w * 0.5).min(h * 0.5).max(0.0);
    let cx = px.clamp(left + r, right - r);
    let cy = py.clamp(top + r, bottom - r);
    let (dx, dy) = (px - cx, py - cy);
    dx * dx + dy * dy <= r * r
}

/// Which chip contains a point given in bar DIPs (origin at the bar's
/// top-left). A chip is hittable over the full bar height, so throwing the
/// pointer against the top edge of the screen still lands on it.
pub fn hit_test_bar(m: &Morph, px: f32, py: f32) -> Hit {
    if !(0.0..bar::HEIGHT).contains(&py) {
        return Hit::Outside;
    }
    let x = px - bar::CHIP_LEFT;
    if m.aw >= 1.0 && x >= 0.0 && x < m.aw {
        return Hit::Main;
    }
    if m.bw >= 1.0 && x >= m.bo && x < m.bo + m.bw {
        return Hit::Bubble;
    }
    Hit::Outside
}

/// The bar's right end (bell, control center button, date and time), for a
/// bar `width` DIPs wide. Hittable over the full bar height and out to the
/// monitor's right edge. All of it opens the control center window.
pub fn hit_test_bar_right(width: f32, px: f32, py: f32) -> Hit {
    if (0.0..bar::HEIGHT).contains(&py) && px >= bell_left(width) && px < width {
        Hit::Control
    } else {
        Hit::Outside
    }
}

/// Left edge of the control center button on a bar `width` DIPs wide.
pub fn control_button_left(width: f32) -> f32 {
    width - bar::EDGE_PAD - bar::CLOCK_WIDTH - bar::ITEM_GAP - bar::CONTROL_WIDTH
}

/// Left edge of the notification bell.
pub fn bell_left(width: f32) -> f32 {
    control_button_left(width) - bar::ITEM_GAP - bar::BELL_WIDTH
}

/// Within the bar's right end (where [`hit_test_bar_right`] says
/// `Control`), whether `px` is on the bell, which opens the notifications.
pub fn opens_notifications(width: f32, px: f32) -> bool {
    px < control_button_left(width) - bar::ITEM_GAP * 0.5
}

/// Likewise, whether `px` is on the date and time, which open the calendar.
pub fn opens_calendar(width: f32, px: f32) -> bool {
    px >= control_button_left(width) + bar::CONTROL_WIDTH + bar::ITEM_GAP * 0.5
}

/// Whether the control center shape contains a point given in its window's DIPs.
pub fn hit_test_control(m: &Morph, px: f32, py: f32) -> Hit {
    let left = control::RIGHT - m.cw;
    if in_rounded_rect(px, py, left, control::TOP, m.cw, m.ch, control::RADIUS) {
        Hit::ControlPanel
    } else {
        Hit::Outside
    }
}

/// Top-left corner of the control center window for a monitor
/// `monitor_width` DIPs wide: against the right edge, never off the monitor.
pub fn control_origin(monitor_width: f32) -> (f32, f32) {
    (
        (monitor_width - control::WINDOW_WIDTH).max(0.0),
        bar::HEIGHT,
    )
}

/// Whether the panel shape contains a point given in panel-window DIPs.
pub fn hit_test_panel(m: &Morph, px: f32, py: f32) -> Hit {
    if in_rounded_rect(px, py, panel::MARGIN, panel::TOP, m.pw, m.ph, panel::RADIUS) {
        Hit::Panel
    } else {
        Hit::Outside
    }
}

/// Top-left corner of the panel window, in DIPs relative to the monitor's
/// top-left, for a monitor `monitor_width` DIPs wide. The panel opens under
/// chip A and is pulled left if it would leave the monitor.
pub fn panel_origin(monitor_width: f32) -> (f32, f32) {
    let wanted = bar::CHIP_LEFT - panel::MARGIN;
    let max_x = (monitor_width - panel::WINDOW_WIDTH).max(0.0);
    (wanted.clamp(0.0, max_x), bar::HEIGHT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_sit_on_the_four_pixel_grid() {
        for mode in Mode::ALL {
            let m = target_for(mode);
            for v in [m.aw, m.bw, m.pw, m.ph, m.cw, m.ch] {
                assert_eq!(v % 4.0, 0.0, "{mode:?} {v}");
            }
        }
        assert_eq!(bar::HEIGHT % 4.0, 0.0);
        assert_eq!(bar::CHIP_TOP * 2.0 + bar::CHIP_HEIGHT, bar::HEIGHT);
    }

    #[test]
    fn hidden_second_chip_stays_inside_the_first() {
        for mode in [
            Mode::Idle,
            Mode::Compact,
            Mode::Peek,
            Mode::Expanded,
            Mode::Control,
        ] {
            let m = target_for(mode);
            assert!(m.bo >= 0.0 && m.bo + m.bw <= m.aw, "{mode:?}");
        }
    }

    #[test]
    fn split_chips_are_separate_with_a_gap() {
        let m = target_for(Mode::Split);
        assert_eq!(m.bo - m.aw, bar::CHIP_GAP);
        let y = 16.0;
        assert_eq!(hit_test_bar(&m, bar::CHIP_LEFT + m.aw - 1.0, y), Hit::Main);
        assert_eq!(
            hit_test_bar(&m, bar::CHIP_LEFT + m.aw + 4.0, y),
            Hit::Outside
        );
        assert_eq!(
            hit_test_bar(&m, bar::CHIP_LEFT + m.bo + 1.0, y),
            Hit::Bubble
        );
        assert_eq!(
            hit_test_bar(&m, bar::CHIP_LEFT + m.bo + m.bw + 1.0, y),
            Hit::Outside
        );
    }

    #[test]
    fn chips_are_hittable_at_the_very_top_edge_but_not_below_the_bar() {
        let m = target_for(Mode::Compact);
        assert_eq!(hit_test_bar(&m, bar::CHIP_LEFT + 10.0, 0.0), Hit::Main);
        assert_eq!(
            hit_test_bar(&m, bar::CHIP_LEFT + 10.0, bar::HEIGHT - 0.5),
            Hit::Main
        );
        assert_eq!(
            hit_test_bar(&m, bar::CHIP_LEFT + 10.0, bar::HEIGHT),
            Hit::Outside
        );
        assert_eq!(hit_test_bar(&m, bar::CHIP_LEFT - 1.0, 10.0), Hit::Outside);
    }

    #[test]
    fn idle_has_nothing_to_hit() {
        let m = target_for(Mode::Idle);
        let mut x = 0.0;
        while x < 600.0 {
            assert_eq!(hit_test_bar(&m, x, 16.0), Hit::Outside);
            x += 3.0;
        }
    }

    #[test]
    fn panel_corners_are_round_and_closed_panel_hits_nothing() {
        let open = target_for(Mode::Expanded);
        let (l, t) = (panel::MARGIN, panel::TOP);
        assert_eq!(hit_test_panel(&open, l + 1.0, t + 1.0), Hit::Outside);
        assert_eq!(
            hit_test_panel(&open, l + panel::RADIUS, t + panel::RADIUS),
            Hit::Panel
        );
        assert_eq!(
            hit_test_panel(&open, l + open.pw - 0.5, t + 80.0),
            Hit::Panel
        );
        assert_eq!(
            hit_test_panel(&open, l + open.pw + 0.5, t + 80.0),
            Hit::Outside
        );
        assert_eq!(
            hit_test_panel(&open, l + 80.0, t + open.ph + 0.5),
            Hit::Outside
        );
        let closed = target_for(Mode::Compact);
        assert_eq!(hit_test_panel(&closed, l + 40.0, t + 4.0), Hit::Outside);
    }

    #[test]
    fn open_panel_fits_its_window_with_shadow_room() {
        let m = target_for(Mode::Expanded);
        assert!(panel::MARGIN + m.pw + panel::MARGIN <= panel::WINDOW_WIDTH);
        assert!(panel::TOP + m.ph + panel::MARGIN <= panel::WINDOW_HEIGHT);
    }

    #[test]
    fn panel_opens_under_the_chip_and_stays_on_the_monitor() {
        // Wide monitor: directly under chip A.
        let (x, y) = panel_origin(1920.0);
        assert_eq!(x + panel::MARGIN, bar::CHIP_LEFT);
        assert_eq!(y, bar::HEIGHT);
        // Narrow monitors: pulled left, never off either edge.
        for width in [300.0, 440.0, 460.0, 800.0] {
            let (x, _) = panel_origin(width);
            assert!(x >= 0.0, "{width}");
            assert!(
                x + panel::WINDOW_WIDTH <= width.max(panel::WINDOW_WIDTH),
                "{width}"
            );
        }
    }

    #[test]
    fn opening_the_panel_keeps_the_chips_underneath() {
        let split = target(Mode::Split, Mode::Split);
        let open = target(Mode::Expanded, Mode::Split);
        assert_eq!((open.aw, open.bo, open.bw), (split.aw, split.bo, split.bw));
        assert!(shows_second(Mode::Expanded, Mode::Split));
        assert!(!shows_second(Mode::Expanded, Mode::Compact));
        // From idle there is no chip, so one appears for the panel to hang from.
        assert_eq!(
            target(Mode::Expanded, Mode::Idle).aw,
            target_for(Mode::Compact).aw
        );
    }

    #[test]
    fn opening_the_panel_counts_as_growing_and_closing_as_shrinking() {
        assert!(target_for(Mode::Expanded).area() > target_for(Mode::Compact).area());
        assert!(target_for(Mode::Split).area() > target_for(Mode::Compact).area());
        assert!(target_for(Mode::Peek).area() > target_for(Mode::Compact).area());
        assert!(target_for(Mode::Idle).area() < target_for(Mode::Compact).area());
    }

    #[test]
    fn control_center_opens_at_the_right_and_leaves_the_chips_alone() {
        for base in [Mode::Idle, Mode::Compact, Mode::Split] {
            let (rest, open) = (target(base, base), target(Mode::Control, base));
            assert_eq!((open.aw, open.bo, open.bw), (rest.aw, rest.bo, rest.bw));
            assert_eq!(open.ph, 0.0);
            assert_eq!(
                (open.cw, open.ch),
                (control::OPEN_WIDTH, control::OPEN_HEIGHT)
            );
        }
        assert_eq!(target_for(Mode::Expanded).ch, 0.0);
        assert!(target_for(Mode::Control).area() > target_for(Mode::Compact).area());
    }

    #[test]
    fn control_center_fits_its_window_and_stays_on_the_monitor() {
        const { assert!(control::RIGHT + control::MARGIN <= control::WINDOW_WIDTH) };
        const {
            assert!(control::TOP + control::OPEN_HEIGHT + control::MARGIN <= control::WINDOW_HEIGHT)
        };
        for width in [300.0, 376.0, 800.0, 1920.0] {
            let (x, y) = control_origin(width);
            assert!(x >= 0.0 && x + control::WINDOW_WIDTH <= width.max(control::WINDOW_WIDTH));
            assert_eq!(y, bar::HEIGHT);
        }
        let open = target_for(Mode::Control);
        let mid = control::RIGHT - 100.0;
        assert_eq!(
            hit_test_control(&open, mid, control::TOP + 40.0),
            Hit::ControlPanel
        );
        assert_eq!(
            hit_test_control(&open, control::RIGHT + 1.0, control::TOP + 40.0),
            Hit::Outside
        );
        assert_eq!(
            hit_test_control(&target_for(Mode::Compact), mid, control::TOP + 4.0),
            Hit::Outside
        );
    }

    #[test]
    fn bar_right_end_is_hittable_out_to_the_screen_edge() {
        let w = 1920.0;
        assert_eq!(hit_test_bar_right(w, w - 1.0, 0.0), Hit::Control);
        assert_eq!(
            hit_test_bar_right(w, bell_left(w) + 1.0, 31.0),
            Hit::Control
        );
        assert_eq!(
            hit_test_bar_right(w, bell_left(w) - 1.0, 16.0),
            Hit::Outside
        );
        assert_eq!(hit_test_bar_right(w, w - 10.0, 32.0), Hit::Outside);
    }

    #[test]
    fn bell_opens_notifications_date_opens_calendar() {
        let w = 1920.0;
        let button = control_button_left(w);
        assert!(opens_notifications(w, bell_left(w) + 10.0));
        assert!(!opens_notifications(w, button + 1.0));
        assert!(!opens_notifications(w, button + bar::CONTROL_WIDTH - 1.0));
        assert!(!opens_notifications(w, w - 20.0));
        assert!(opens_calendar(w, w - 20.0));
        assert!(!opens_calendar(w, button + 1.0));
        assert!(!opens_calendar(w, bell_left(w) + 10.0));
    }

    #[test]
    fn second_chip_stands_alone_when_there_is_no_main_activity() {
        let m = target_view(View {
            second: true,
            ..View::default()
        });
        assert_eq!((m.aw, m.bo), (0.0, 0.0));
        assert!(m.bw > 0.0);
        assert_eq!(hit_test_bar(&m, bar::CHIP_LEFT + 10.0, 16.0), Hit::Bubble);
    }
}
