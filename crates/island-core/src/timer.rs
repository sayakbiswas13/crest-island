//! A countdown timer and a stopwatch. Pure: the time is passed in, in
//! seconds on any steady clock.

/// The longest countdown that can be set: one minute short of a day.
pub const TIMER_MAX: f64 = 24.0 * 3600.0 - 60.0;
/// What a fresh timer is set to.
pub const TIMER_DEFAULT: f64 = 5.0 * 60.0;
/// How long a finished timer says so before it clears itself.
pub const DONE_HOLD: f64 = 60.0;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Count {
    /// Not started: `set` is what Start would count down from.
    Idle,
    /// Ends at this time.
    Running(f64),
    /// Stopped with this much left.
    Paused(f64),
    /// Ran out at this time.
    Done(f64),
}

/// What the timer is doing, for display.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum TimerPhase {
    #[default]
    Idle,
    Running,
    Paused,
    Done,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Timer {
    set: f64,
    count: Count,
}

impl Default for Timer {
    fn default() -> Self {
        Self {
            set: TIMER_DEFAULT,
            count: Count::Idle,
        }
    }
}

impl Timer {
    pub fn phase(&self) -> TimerPhase {
        match self.count {
            Count::Idle => TimerPhase::Idle,
            Count::Running(_) => TimerPhase::Running,
            Count::Paused(_) => TimerPhase::Paused,
            Count::Done(_) => TimerPhase::Done,
        }
    }

    /// Seconds to show: what is left, or what it is set to while idle.
    pub fn left(&self, now: f64) -> f64 {
        match self.count {
            Count::Idle => self.set,
            Count::Running(end) => (end - now).max(0.0),
            Count::Paused(left) => left,
            Count::Done(_) => 0.0,
        }
    }

    /// Start can do something.
    pub fn can_start(&self) -> bool {
        self.count == Count::Idle && self.set >= 1.0
    }

    /// Add (or with a negative number take away) seconds: from the setting
    /// while idle, from what is left while it counts. A finished timer is
    /// set afresh. Taking away never ends a running timer early: it stops
    /// at one second.
    pub fn add(&mut self, seconds: f64, now: f64) {
        match self.count {
            Count::Idle => self.set = (self.set + seconds).clamp(0.0, TIMER_MAX),
            Count::Running(end) => {
                let left = (end - now + seconds).clamp(1.0, TIMER_MAX);
                self.count = Count::Running(now + left);
            }
            Count::Paused(left) => {
                self.count = Count::Paused((left + seconds).clamp(1.0, TIMER_MAX));
            }
            Count::Done(_) => {
                self.set = seconds.clamp(0.0, TIMER_MAX);
                self.count = Count::Idle;
            }
        }
    }

    /// The main button: start, pause, carry on, or put a finished timer
    /// away.
    pub fn press(&mut self, now: f64) {
        self.count = match self.count {
            Count::Idle if self.set >= 1.0 => Count::Running(now + self.set),
            Count::Idle => Count::Idle,
            Count::Running(end) => Count::Paused((end - now).max(0.0)),
            Count::Paused(left) => Count::Running(now + left),
            Count::Done(_) => Count::Idle,
        };
    }

    /// Stop counting and go back to the setting. Pressed while idle, the
    /// setting itself is cleared.
    pub fn clear(&mut self) {
        if self.count == Count::Idle {
            self.set = 0.0;
        }
        self.count = Count::Idle;
    }

    /// Move time on. `true` exactly once, when the countdown runs out.
    pub fn tick(&mut self, now: f64) -> bool {
        match self.count {
            Count::Running(end) if now >= end => {
                self.count = Count::Done(end);
                true
            }
            Count::Done(at) if now >= at + DONE_HOLD => {
                self.count = Count::Idle;
                false
            }
            _ => false,
        }
    }

    /// When [`Timer::tick`] next has something to do, if ever.
    pub fn deadline(&self) -> Option<f64> {
        match self.count {
            Count::Running(end) => Some(end),
            Count::Done(at) => Some(at + DONE_HOLD),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Stopwatch {
    /// Seconds counted before the current run.
    before: f64,
    /// When the current run began.
    since: Option<f64>,
}

impl Stopwatch {
    pub fn running(&self) -> bool {
        self.since.is_some()
    }

    pub fn elapsed(&self, now: f64) -> f64 {
        self.before + self.since.map_or(0.0, |t| (now - t).max(0.0))
    }

    /// Nothing counted and not running.
    pub fn is_zero(&self) -> bool {
        self.since.is_none() && self.before == 0.0
    }

    /// Start, or stop and keep the count.
    pub fn press(&mut self, now: f64) {
        match self.since.take() {
            Some(t) => self.before += (now - t).max(0.0),
            None => self.since = Some(now),
        }
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

/// "M:SS", or "H:MM:SS" from an hour up. A countdown rounds up (`up`), so
/// it reads 0:01 until the last second is over; a count upward rounds down.
pub fn clock_text(seconds: f64, up: bool) -> String {
    let s = seconds.max(0.0);
    let whole = if up {
        (s - 1e-6).ceil().max(0.0)
    } else {
        s.floor()
    } as u64;
    let (h, m, s) = (whole / 3600, whole / 60 % 60, whole % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_timer_counts_down_pauses_and_finishes_once() {
        let mut t = Timer::default();
        assert_eq!((t.phase(), t.left(0.0)), (TimerPhase::Idle, TIMER_DEFAULT));
        t.press(10.0);
        assert_eq!(t.phase(), TimerPhase::Running);
        assert_eq!(t.left(70.0), 240.0);
        assert_eq!(t.deadline(), Some(310.0));
        // Paused: the time stands still, and carries on from there.
        t.press(70.0);
        assert_eq!((t.phase(), t.left(500.0)), (TimerPhase::Paused, 240.0));
        assert_eq!(t.deadline(), None);
        t.press(1000.0);
        assert!(!t.tick(1239.9));
        assert!(t.tick(1240.0));
        assert!(!t.tick(1240.1), "it finishes once");
        assert_eq!((t.phase(), t.left(1241.0)), (TimerPhase::Done, 0.0));
        // Left alone it clears itself, back to what it was set to.
        assert!(!t.tick(1240.0 + DONE_HOLD));
        assert_eq!((t.phase(), t.left(0.0)), (TimerPhase::Idle, TIMER_DEFAULT));
    }

    #[test]
    fn time_is_added_and_taken_within_limits() {
        let mut t = Timer::default();
        t.add(60.0, 0.0);
        assert_eq!(t.left(0.0), 360.0);
        t.add(-1000.0, 0.0);
        assert_eq!(t.left(0.0), 0.0);
        assert!(!t.can_start());
        t.press(0.0);
        assert_eq!(t.phase(), TimerPhase::Idle, "nothing to count");
        t.add(1e9, 0.0);
        assert_eq!(t.left(0.0), TIMER_MAX);
        // While it runs, time is added to what is left; taking away stops
        // at one second and does not end it.
        let mut t = Timer::default();
        t.press(0.0);
        t.add(60.0, 100.0);
        assert_eq!(t.left(100.0), 260.0);
        t.add(-1e6, 100.0);
        assert_eq!(t.left(100.0), 1.0);
        assert!(!t.tick(100.0));
        assert!(t.tick(101.0));
        // Time added to a finished timer sets a new one.
        t.add(300.0, 200.0);
        assert_eq!((t.phase(), t.left(200.0)), (TimerPhase::Idle, 300.0));
    }

    #[test]
    fn clear_stops_then_empties() {
        let mut t = Timer::default();
        t.press(0.0);
        t.clear();
        assert_eq!((t.phase(), t.left(0.0)), (TimerPhase::Idle, TIMER_DEFAULT));
        t.clear();
        assert_eq!(t.left(0.0), 0.0);
    }

    #[test]
    fn a_stopwatch_keeps_its_count_across_stops() {
        let mut w = Stopwatch::default();
        assert!(w.is_zero());
        w.press(5.0);
        assert!(w.running());
        assert_eq!(w.elapsed(15.0), 10.0);
        w.press(15.0);
        assert_eq!(w.elapsed(99.0), 10.0);
        assert!(!w.is_zero());
        w.press(100.0);
        assert_eq!(w.elapsed(102.5), 12.5);
        w.reset();
        assert!(w.is_zero());
    }

    #[test]
    fn times_read_as_a_clock() {
        assert_eq!(clock_text(299.2, true), "5:00");
        assert_eq!(clock_text(0.4, true), "0:01");
        assert_eq!(clock_text(0.0, true), "0:00");
        assert_eq!(clock_text(59.9, false), "0:59");
        assert_eq!(clock_text(3725.0, false), "1:02:05");
        assert_eq!(clock_text(-3.0, false), "0:00");
    }
}
