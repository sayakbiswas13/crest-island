//! Pointer rules for the Phase 1 demo: when hover or click opens the panel,
//! when it closes again, and how long a peek lasts. Pure and time-injected.
//!
//! The full priority-queue state machine arrives in Phase 2 and will own this.

use crate::layout::{Hit, Mode, Panel, View};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExpandTrigger {
    Hover,
    Click,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum InteractionEvent {
    /// Pointer position changed (or the shape moved under a still pointer).
    Pointer(Hit),
    Down,
    Up,
    /// Choose the resting mode (motion lab buttons).
    SetBase(Mode),
    /// Hold the island expanded regardless of the pointer (motion lab).
    Pin(bool),
    SetTrigger(ExpandTrigger),
    /// Grow the chip to show an alert, then shrink back by itself.
    Peek,
    /// End a peek now (an explicit state change from the lab or a test).
    EndPeek,
    /// Bring the second chip out for a while, then merge it back.
    Second,
    EndSecond,
    /// Hold the control center open regardless of the pointer (motion lab).
    PinControl(bool),
    /// Chip A opens the control center (its page is the app's to choose),
    /// not a panel of its own.
    MainOpensControl(bool),
    /// Let go of a press without it counting as a click.
    CancelPress,
    /// Close whichever drop-down is open (an action in it was carried out).
    Close,
    /// A deadline returned earlier has passed.
    Tick,
}

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct InteractionOutput {
    /// The mode to show changed.
    pub mode: Option<Mode>,
    /// Press feedback should start (`true`) or release (`false`).
    pub press: Option<bool>,
    /// A click landed on the island (after the release).
    pub clicked: Option<Hit>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Pending {
    Expand(f64),
    Collapse(f64),
}

#[derive(Clone, Debug)]
pub struct Interaction {
    base: Mode,
    trigger: ExpandTrigger,
    expanded: bool,
    pinned: bool,
    hit: Hit,
    pressed: Option<Hit>,
    pending: Option<Pending>,
    peek_until: Option<f64>,
    second_until: Option<f64>,
    /// The open drop-down is the control center, not the activity panel.
    control: bool,
    pinned_control: bool,
    main_control: bool,
}

impl Interaction {
    /// Hover must rest this long before the island expands.
    pub const HOVER_INTENT: f64 = 0.12;
    /// Pointer may leave this long before a hover-expanded island collapses.
    pub const LEAVE_GRACE_HOVER: f64 = 0.30;
    /// Same, when it was opened by a click: long enough to come back to it
    /// (a click anywhere else closes it at once).
    pub const LEAVE_GRACE_CLICK: f64 = 2.5;
    /// How long a peek stays grown.
    pub const PEEK_HOLD: f64 = 1.8;

    pub fn new(base: Mode, trigger: ExpandTrigger) -> Self {
        Self {
            base,
            trigger,
            expanded: false,
            pinned: false,
            hit: Hit::Outside,
            pressed: None,
            pending: None,
            peek_until: None,
            second_until: None,
            control: false,
            pinned_control: false,
            main_control: false,
        }
    }

    pub fn panel(&self) -> Panel {
        if self.pinned_control || (self.expanded && self.control && !self.pinned) {
            Panel::Control
        } else if self.expanded || self.pinned {
            Panel::Activity
        } else {
            Panel::None
        }
    }

    /// Everything the bar should show now.
    pub fn view(&self) -> View {
        let panel = self.panel();
        View {
            chip: self.base != Mode::Idle || panel == Panel::Activity,
            peek: self.peek_until.is_some() && panel == Panel::None,
            second: self.base == Mode::Split || self.second_until.is_some(),
            panel,
        }
    }

    /// The dominant mode of [`Interaction::view`], for display.
    pub fn mode(&self) -> Mode {
        let v = self.view();
        match v.panel {
            Panel::Control => Mode::Control,
            Panel::Activity => Mode::Expanded,
            Panel::None if v.peek => Mode::Peek,
            Panel::None if v.second => Mode::Split,
            Panel::None => self.base,
        }
    }

    pub fn base(&self) -> Mode {
        self.base
    }

    pub fn is_pressed(&self) -> bool {
        self.pressed.is_some()
    }

    /// When `Tick` should next be delivered, if at all.
    pub fn deadline(&self) -> Option<f64> {
        let pending = match self.pending {
            Some(Pending::Expand(t) | Pending::Collapse(t)) => Some(t),
            None => None,
        };
        [pending, self.peek_until, self.second_until]
            .into_iter()
            .flatten()
            .reduce(f64::min)
    }

    pub fn handle(&mut self, ev: InteractionEvent, now: f64) -> InteractionOutput {
        let before = self.view();
        let mut out = InteractionOutput::default();
        match ev {
            InteractionEvent::Pointer(hit) => {
                let was_inside = self.hit != Hit::Outside;
                let inside = hit != Hit::Outside;
                self.hit = hit;
                if inside && !was_inside {
                    if self.expanded {
                        // Came back in time: cancel the collapse.
                        self.pending = None;
                    } else if self.trigger == ExpandTrigger::Hover {
                        self.pending = Some(Pending::Expand(now + Self::HOVER_INTENT));
                    }
                } else if !inside && was_inside {
                    if self.expanded {
                        let grace = match self.trigger {
                            ExpandTrigger::Hover => Self::LEAVE_GRACE_HOVER,
                            ExpandTrigger::Click => Self::LEAVE_GRACE_CLICK,
                        };
                        self.pending = Some(Pending::Collapse(now + grace));
                    } else {
                        self.pending = None;
                    }
                    if self.pressed.take().is_some() {
                        out.press = Some(false);
                    }
                }
            }
            InteractionEvent::Down => {
                if self.hit != Hit::Outside && self.pressed.is_none() {
                    self.pressed = Some(self.hit);
                    out.press = Some(true);
                }
            }
            InteractionEvent::Up => {
                if let Some(origin) = self.pressed.take() {
                    out.press = Some(false);
                    if self.hit != Hit::Outside {
                        out.clicked = Some(origin);
                        // The volume chip and the bar button open the
                        // control center; the activity chip opens its panel.
                        let wants = match origin {
                            Hit::Main => Some(self.main_control),
                            Hit::Bubble | Hit::Control => Some(true),
                            _ => None,
                        };
                        let by_click = self.trigger == ExpandTrigger::Click
                            || matches!(origin, Hit::Bubble | Hit::Control);
                        if let (Some(control), true) = (wants, by_click) {
                            if !self.expanded {
                                self.expanded = true;
                                self.control = control;
                            } else if self.control != control {
                                // The other drop-down is open: switch.
                                self.control = control;
                            } else if !self.pinned && !self.pinned_control {
                                // Clicking the same thing again closes it.
                                self.expanded = false;
                            }
                            self.pending = None;
                        }
                    }
                }
            }
            InteractionEvent::SetBase(mode) => {
                self.base = if matches!(mode, Mode::Expanded | Mode::Peek | Mode::Control) {
                    self.base
                } else {
                    mode
                };
            }
            InteractionEvent::Pin(on) => {
                self.pinned = on;
                if !on && self.hit == Hit::Outside {
                    self.expanded = false;
                    self.pending = None;
                }
            }
            InteractionEvent::SetTrigger(trigger) => {
                self.trigger = trigger;
                if matches!(self.pending, Some(Pending::Expand(_))) {
                    self.pending = None;
                }
            }
            InteractionEvent::Peek => self.peek_until = Some(now + Self::PEEK_HOLD),
            InteractionEvent::EndPeek => self.peek_until = None,
            InteractionEvent::Second => self.second_until = Some(now + Self::PEEK_HOLD),
            InteractionEvent::EndSecond => self.second_until = None,
            InteractionEvent::PinControl(on) => {
                self.pinned_control = on;
                if !on && self.hit == Hit::Outside && self.control {
                    self.expanded = false;
                    self.pending = None;
                }
            }
            InteractionEvent::MainOpensControl(on) => self.main_control = on,
            InteractionEvent::CancelPress => {
                if self.pressed.take().is_some() {
                    out.press = Some(false);
                }
            }
            InteractionEvent::Close => {
                if !self.pinned && !self.pinned_control {
                    self.expanded = false;
                    self.pending = None;
                }
            }
            InteractionEvent::Tick => {
                if self.peek_until.is_some_and(|t| now >= t) {
                    self.peek_until = None;
                }
                if self.second_until.is_some_and(|t| now >= t) {
                    self.second_until = None;
                }
                match self.pending {
                    Some(Pending::Expand(t)) if now >= t => {
                        self.pending = None;
                        if self.hit != Hit::Outside {
                            self.expanded = true;
                            self.control = matches!(self.hit, Hit::Control | Hit::ControlPanel)
                                || (self.hit == Hit::Main && self.main_control);
                        }
                    }
                    Some(Pending::Collapse(t)) if now >= t => {
                        self.pending = None;
                        if self.hit == Hit::Outside {
                            self.expanded = false;
                        }
                    }
                    _ => {}
                }
            }
        }
        if self.view() != before {
            out.mode = Some(self.mode());
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use InteractionEvent as E;

    #[test]
    fn close_and_cancel_press() {
        let mut i = Interaction::new(Mode::Idle, ExpandTrigger::Click);
        i.handle(E::Pointer(Hit::Control), 1.0);
        i.handle(E::Down, 1.0);
        assert_eq!(i.handle(E::Up, 1.1).mode, Some(Mode::Control));
        // A press that is cancelled is not a click: it stays open.
        i.handle(E::Down, 2.0);
        let out = i.handle(E::CancelPress, 2.1);
        assert_eq!(
            (out.press, out.mode, out.clicked),
            (Some(false), None, None)
        );
        assert_eq!(i.handle(E::Up, 2.2).mode, None);
        assert_eq!(i.handle(E::Close, 3.0).mode, Some(Mode::Idle));
        assert_eq!(i.handle(E::Close, 3.1).mode, None);
    }

    fn hover() -> Interaction {
        Interaction::new(Mode::Compact, ExpandTrigger::Hover)
    }

    #[test]
    fn hover_expands_only_after_the_intent_delay() {
        let mut i = hover();
        assert_eq!(i.handle(E::Pointer(Hit::Main), 1.0).mode, None);
        assert_eq!(i.deadline(), Some(1.0 + Interaction::HOVER_INTENT));
        assert_eq!(i.handle(E::Tick, 1.05).mode, None, "too early");
        assert_eq!(i.handle(E::Tick, 1.12).mode, Some(Mode::Expanded));
        assert_eq!(i.deadline(), None);
    }

    #[test]
    fn passing_over_quickly_does_not_expand() {
        let mut i = hover();
        i.handle(E::Pointer(Hit::Main), 1.0);
        i.handle(E::Pointer(Hit::Outside), 1.05);
        assert_eq!(i.deadline(), None);
        assert_eq!(i.handle(E::Tick, 1.2).mode, None);
        assert_eq!(i.mode(), Mode::Compact);
    }

    #[test]
    fn leaving_collapses_after_grace_and_returning_cancels() {
        let mut i = hover();
        i.handle(E::Pointer(Hit::Main), 0.0);
        i.handle(E::Tick, 0.2);
        assert_eq!(i.mode(), Mode::Expanded);

        i.handle(E::Pointer(Hit::Outside), 1.0);
        i.handle(E::Pointer(Hit::Main), 1.1);
        assert_eq!(i.handle(E::Tick, 1.4).mode, None, "returned in time");
        assert_eq!(i.mode(), Mode::Expanded);

        i.handle(E::Pointer(Hit::Outside), 2.0);
        assert_eq!(i.handle(E::Tick, 2.31).mode, Some(Mode::Compact));
    }

    #[test]
    fn click_trigger_ignores_hover_and_expands_on_release_inside() {
        let mut i = Interaction::new(Mode::Idle, ExpandTrigger::Click);
        i.handle(E::Pointer(Hit::Main), 0.0);
        assert_eq!(i.deadline(), None);
        let down = i.handle(E::Down, 0.1);
        assert_eq!((down.press, down.mode), (Some(true), None));
        let up = i.handle(E::Up, 0.15);
        assert_eq!(up.press, Some(false));
        assert_eq!(up.clicked, Some(Hit::Main));
        assert_eq!(up.mode, Some(Mode::Expanded));
    }

    #[test]
    fn dragging_off_cancels_the_click_and_releases_the_press() {
        let mut i = Interaction::new(Mode::Idle, ExpandTrigger::Click);
        i.handle(E::Pointer(Hit::Main), 0.0);
        i.handle(E::Down, 0.1);
        let leave = i.handle(E::Pointer(Hit::Outside), 0.2);
        assert_eq!(leave.press, Some(false));
        let up = i.handle(E::Up, 0.3);
        assert_eq!((up.clicked, up.mode, up.press), (None, None, None));
    }

    #[test]
    fn press_outside_the_shape_is_ignored() {
        let mut i = hover();
        assert_eq!(i.handle(E::Down, 0.0), InteractionOutput::default());
        assert_eq!(i.handle(E::Up, 0.1), InteractionOutput::default());
    }

    #[test]
    fn pin_holds_expanded_and_unpin_returns_to_base() {
        let mut i = hover();
        assert_eq!(i.handle(E::Pin(true), 0.0).mode, Some(Mode::Expanded));
        // The chips under the open panel change, so the view does too.
        assert_eq!(
            i.handle(E::SetBase(Mode::Split), 0.1).mode,
            Some(Mode::Expanded)
        );
        assert_eq!(i.handle(E::Pin(false), 0.2).mode, Some(Mode::Split));
    }

    #[test]
    fn base_changes_show_immediately_when_not_expanded() {
        let mut i = hover();
        assert_eq!(
            i.handle(E::SetBase(Mode::Split), 0.0).mode,
            Some(Mode::Split)
        );
        assert_eq!(i.handle(E::SetBase(Mode::Idle), 0.1).mode, Some(Mode::Idle));
        assert_eq!(
            i.handle(E::SetBase(Mode::Expanded), 0.2).mode,
            None,
            "not a base"
        );
    }

    #[test]
    fn moving_between_main_and_bubble_is_not_a_leave() {
        let mut i = Interaction::new(Mode::Split, ExpandTrigger::Hover);
        i.handle(E::Pointer(Hit::Main), 0.0);
        i.handle(E::Pointer(Hit::Bubble), 0.05);
        assert_eq!(i.handle(E::Tick, 0.12).mode, Some(Mode::Expanded));
    }

    #[test]
    fn peek_grows_then_returns_by_itself() {
        let mut i = Interaction::new(Mode::Compact, ExpandTrigger::Click);
        assert_eq!(i.handle(E::Peek, 1.0).mode, Some(Mode::Peek));
        assert_eq!(i.deadline(), Some(1.0 + Interaction::PEEK_HOLD));
        assert_eq!(i.handle(E::Tick, 2.0).mode, None, "still holding");
        assert_eq!(
            i.handle(E::Tick, 1.0 + Interaction::PEEK_HOLD).mode,
            Some(Mode::Compact)
        );
        assert_eq!(i.deadline(), None);
    }

    #[test]
    fn a_second_peek_extends_the_first_and_peek_is_never_a_base() {
        let mut i = Interaction::new(Mode::Compact, ExpandTrigger::Click);
        i.handle(E::Peek, 0.0);
        assert_eq!(i.handle(E::Peek, 1.0).mode, None);
        assert_eq!(
            i.handle(E::Tick, 1.9).mode,
            None,
            "extended past the first deadline"
        );
        assert_eq!(i.handle(E::SetBase(Mode::Peek), 2.0).mode, None);
        assert_eq!(i.base(), Mode::Compact);
        assert_eq!(i.handle(E::EndPeek, 2.1).mode, Some(Mode::Compact));
        assert_eq!(i.deadline(), None);
    }

    #[test]
    fn open_panel_wins_over_a_peek_and_base_change_shows_after_the_peek() {
        let mut i = Interaction::new(Mode::Compact, ExpandTrigger::Click);
        i.handle(E::Pin(true), 0.0);
        assert_eq!(i.handle(E::Peek, 0.1).mode, None);
        assert_eq!(i.mode(), Mode::Expanded);
        i.handle(E::Pin(false), 0.2);
        assert_eq!(i.mode(), Mode::Peek);
        i.handle(E::SetBase(Mode::Split), 0.3);
        assert_eq!(i.handle(E::Tick, 5.0).mode, Some(Mode::Split));
    }

    #[test]
    fn clicking_the_chip_again_closes_the_panel_but_clicking_the_panel_does_not() {
        let mut i = Interaction::new(Mode::Compact, ExpandTrigger::Click);
        i.handle(E::Pointer(Hit::Main), 0.0);
        i.handle(E::Down, 0.1);
        assert_eq!(i.handle(E::Up, 0.15).mode, Some(Mode::Expanded));
        i.handle(E::Pointer(Hit::Panel), 0.3);
        i.handle(E::Down, 0.4);
        assert_eq!(i.handle(E::Up, 0.45).mode, None);
        i.handle(E::Pointer(Hit::Main), 0.6);
        i.handle(E::Down, 0.7);
        assert_eq!(i.handle(E::Up, 0.75).mode, Some(Mode::Compact));
    }

    #[test]
    fn click_opened_panel_closes_after_the_pointer_leaves_chip_and_panel() {
        let mut i = Interaction::new(Mode::Compact, ExpandTrigger::Click);
        i.handle(E::Pointer(Hit::Main), 0.0);
        i.handle(E::Down, 0.1);
        // The app re-reads the pointer after every button event.
        i.handle(E::Up, 0.15);
        i.handle(E::Pointer(Hit::Main), 0.15);
        // Across the gap between the bar and the panel, then rest inside.
        i.handle(E::Pointer(Hit::Outside), 0.3);
        i.handle(E::Pointer(Hit::Panel), 0.35);
        assert_eq!(
            i.handle(E::Tick, 2.0).mode,
            None,
            "resting in the panel keeps it open"
        );
        assert_eq!(i.deadline(), None);
        i.handle(E::Pointer(Hit::Outside), 3.0);
        assert_eq!(i.deadline(), Some(3.0 + Interaction::LEAVE_GRACE_CLICK));
        assert_eq!(
            i.handle(E::Tick, 3.0 + Interaction::LEAVE_GRACE_CLICK).mode,
            Some(Mode::Compact)
        );
    }

    fn click(i: &mut Interaction, hit: Hit, t: f64) -> Option<Mode> {
        i.handle(E::Pointer(hit), t);
        i.handle(E::Down, t + 0.01);
        i.handle(E::Up, t + 0.02).mode
    }

    #[test]
    fn bar_button_toggles_the_control_center_even_with_the_hover_trigger() {
        for trigger in [ExpandTrigger::Click, ExpandTrigger::Hover] {
            let mut i = Interaction::new(Mode::Idle, trigger);
            assert_eq!(click(&mut i, Hit::Control, 0.0), Some(Mode::Control));
            assert_eq!(i.view().panel, Panel::Control);
            assert!(
                !i.view().chip,
                "no activity chip appears for the control center"
            );
            assert_eq!(
                click(&mut i, Hit::ControlPanel, 1.0),
                None,
                "clicks inside keep it open"
            );
            assert_eq!(click(&mut i, Hit::Control, 2.0), Some(Mode::Idle));
        }
    }

    #[test]
    fn opening_one_drop_down_switches_from_the_other() {
        let mut i = Interaction::new(Mode::Compact, ExpandTrigger::Click);
        assert_eq!(click(&mut i, Hit::Main, 0.0), Some(Mode::Expanded));
        assert_eq!(click(&mut i, Hit::Control, 1.0), Some(Mode::Control));
        assert_eq!(click(&mut i, Hit::Main, 2.0), Some(Mode::Expanded));
        assert_eq!(click(&mut i, Hit::Main, 3.0), Some(Mode::Compact));
    }

    #[test]
    fn control_center_closes_after_the_pointer_leaves() {
        let mut i = Interaction::new(Mode::Compact, ExpandTrigger::Click);
        click(&mut i, Hit::Control, 0.0);
        i.handle(E::Pointer(Hit::ControlPanel), 0.5);
        assert_eq!(i.deadline(), None);
        i.handle(E::Pointer(Hit::Outside), 3.0);
        assert_eq!(
            i.handle(E::Tick, 3.0 + Interaction::LEAVE_GRACE_CLICK).mode,
            Some(Mode::Compact)
        );
    }

    #[test]
    fn second_chip_comes_out_then_merges_back_and_opens_the_control_center() {
        let mut i = Interaction::new(Mode::Idle, ExpandTrigger::Click);
        assert_eq!(i.handle(E::Second, 1.0).mode, Some(Mode::Split));
        assert!(i.view().second && !i.view().chip);
        assert_eq!(i.handle(E::Second, 2.0).mode, None, "extends");
        assert_eq!(i.handle(E::Tick, 1.0 + Interaction::PEEK_HOLD).mode, None);
        assert_eq!(click(&mut i, Hit::Bubble, 2.5), Some(Mode::Control));
        assert_eq!(
            i.handle(E::Tick, 2.0 + Interaction::PEEK_HOLD).mode,
            Some(Mode::Control)
        );
        assert!(!i.view().second);
    }

    #[test]
    fn pinning_the_control_center_holds_it_open() {
        let mut i = Interaction::new(Mode::Compact, ExpandTrigger::Click);
        assert_eq!(i.handle(E::PinControl(true), 0.0).mode, Some(Mode::Control));
        assert_eq!(
            i.handle(E::PinControl(false), 1.0).mode,
            Some(Mode::Compact)
        );
    }
    #[test]
    fn chip_a_can_open_the_control_center_instead_of_its_panel() {
        let mut i = Interaction::new(Mode::Compact, ExpandTrigger::Click);
        i.handle(InteractionEvent::MainOpensControl(true), 0.0);
        i.handle(InteractionEvent::Pointer(Hit::Main), 0.0);
        i.handle(InteractionEvent::Down, 0.1);
        let out = i.handle(InteractionEvent::Up, 0.2);
        assert_eq!(out.clicked, Some(Hit::Main));
        assert_eq!(i.panel(), Panel::Control);
        // The same click again closes it.
        i.handle(InteractionEvent::Down, 0.3);
        i.handle(InteractionEvent::Up, 0.4);
        assert_eq!(i.panel(), Panel::None);
    }
}
