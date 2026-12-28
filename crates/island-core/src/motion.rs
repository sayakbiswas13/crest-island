//! The morph: one spring per moving measurement of the bar's chips and panel.
//!
//! `MorphMirror` is the single source of truth for where the shape is right
//! now. The renderer is told what to start (`SpringCmd`) and the compositor
//! plays it; this mirror follows the same curves on the CPU.

use crate::layout::{Morph, PROP_COUNT};
use crate::spring::{Spring, SpringParams};

/// Live-tunable motion values. Defaults are the starting points to tune.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tuning {
    /// Used when the shape grows: quick, no overshoot (the dock's way in).
    pub expand: SpringParams,
    /// Used when the shape shrinks: gentler, no overshoot (the dock's way out).
    pub collapse: SpringParams,
    /// Content starts this long after the shape, seconds.
    pub content_delay: f32,
    /// Content fade-in and fade-out durations, seconds.
    pub content_in: f32,
    pub content_out: f32,
    /// Press feedback duration, seconds (must stay under 0.1).
    pub press: f32,
    /// Multiplies every duration. 10.0 in slow motion.
    pub time_scale: f32,
    /// Replace springs with short fades.
    pub reduced_motion: bool,
}

impl Default for Tuning {
    fn default() -> Self {
        Self {
            expand: SpringParams::new(1.0, 0.26),
            collapse: SpringParams::new(1.0, 0.32),
            content_delay: 0.05,
            content_in: 0.18,
            content_out: 0.09,
            press: 0.08,
            time_scale: 1.0,
            reduced_motion: false,
        }
    }
}

impl Tuning {
    /// Duration of each half of the reduced-motion crossfade, seconds.
    pub const REDUCED_FADE: f32 = 0.08;
}

/// Instruction for the renderer: animate one property.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpringCmd {
    /// Index into [`crate::layout::PROP_NAMES`].
    pub prop: usize,
    pub target: f32,
    /// Units per second, carried from the interrupted motion.
    pub initial_velocity: f32,
    /// Already includes the time scale.
    pub params: SpringParams,
}

#[derive(Clone, Debug)]
pub struct MorphMirror {
    springs: [Spring; PROP_COUNT],
}

impl MorphMirror {
    pub fn at_rest(m: Morph) -> Self {
        Self {
            springs: m.as_array().map(Spring::at_rest),
        }
    }

    pub fn target(&self) -> Morph {
        Morph::from_array(std::array::from_fn(|i| self.springs[i].target()))
    }

    /// The shape at `now`.
    pub fn shape(&self, now: f64) -> Morph {
        Morph::from_array(std::array::from_fn(|i| self.springs[i].value(now)))
    }

    pub fn velocities(&self, now: f64) -> [f32; PROP_COUNT] {
        std::array::from_fn(|i| self.springs[i].velocity(now))
    }

    /// Head for a new shape from wherever we are, at whatever speed we have.
    /// Growing uses the expand spring, shrinking the collapse spring.
    pub fn retarget(&mut self, to: Morph, tuning: &Tuning, now: f64) -> [SpringCmd; PROP_COUNT] {
        let growing = to.area() >= self.target().area();
        let base = if growing {
            tuning.expand
        } else {
            tuning.collapse
        };
        let params = base.slowed(tuning.time_scale.max(0.01));
        let targets = to.as_array();
        std::array::from_fn(|i| {
            let v = self.springs[i].retarget(targets[i], params, now);
            SpringCmd {
                prop: i,
                target: targets[i],
                initial_velocity: v,
                params,
            }
        })
    }

    /// Jump to a shape with no motion (reduced motion, DPI change).
    pub fn snap(&mut self, to: Morph, now: f64) {
        for (s, v) in self.springs.iter_mut().zip(to.as_array()) {
            s.snap(v, now);
        }
    }

    /// Absolute time after which every property is within `eps` of its target.
    pub fn settle_time(&self, eps: f32) -> f64 {
        self.springs
            .iter()
            .map(|s| s.settle_time(eps))
            .fold(0.0, f64::max)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::{target_for, Mode};

    #[test]
    fn growing_uses_expand_and_shrinking_uses_collapse() {
        let t = Tuning::default();
        let mut m = MorphMirror::at_rest(target_for(Mode::Compact));
        let grow = m.retarget(target_for(Mode::Expanded), &t, 0.0);
        assert!(grow.iter().all(|c| c.params == t.expand));
        let shrink = m.retarget(target_for(Mode::Idle), &t, 0.1);
        assert!(shrink.iter().all(|c| c.params == t.collapse));
    }

    #[test]
    fn slow_motion_scales_the_period_only() {
        let t = Tuning {
            time_scale: 10.0,
            ..Tuning::default()
        };
        let mut m = MorphMirror::at_rest(target_for(Mode::Idle));
        let cmds = m.retarget(target_for(Mode::Expanded), &t, 0.0);
        assert!((cmds[0].params.period - t.expand.period * 10.0).abs() < 1e-6);
        assert_eq!(cmds[0].params.damping_ratio, t.expand.damping_ratio);
    }

    #[test]
    fn random_interruptions_never_jump() {
        // Deterministic pseudo-random storm of retargets at awkward moments.
        let t = Tuning::default();
        let mut m = MorphMirror::at_rest(target_for(Mode::Idle));
        let mut seed = 0x2545_F491_4F6C_DD1Du64;
        let mut now = 0.0f64;
        for _ in 0..5000 {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            now += 0.002 + (seed % 97) as f64 * 0.003;
            let mode = Mode::ALL[(seed >> 8) as usize % Mode::ALL.len()];
            let before = m.shape(now).as_array();
            let before_v = m.velocities(now);
            let cmds = m.retarget(target_for(mode), &t, now);
            let after = m.shape(now).as_array();
            let after_v = m.velocities(now);
            for i in 0..PROP_COUNT {
                assert!((before[i] - after[i]).abs() < 1e-2, "value jump on {i}");
                assert!(
                    (before_v[i] - after_v[i]).abs() < 0.5,
                    "velocity jump on {i}"
                );
                assert!((cmds[i].initial_velocity - before_v[i]).abs() < 1e-3);
                assert!(after[i].is_finite() && after_v[i].is_finite());
            }
        }
        // And it still comes to rest exactly on target.
        let end = m.settle_time(0.01) + 0.5;
        assert_eq!(m.shape(end + 10.0), m.target());
    }

    #[test]
    fn overshoot_stays_inside_the_panel_window() {
        use crate::layout::panel;
        let t = Tuning::default();
        for from in Mode::ALL {
            for to in Mode::ALL {
                let mut m = MorphMirror::at_rest(target_for(from));
                m.retarget(target_for(to), &t, 0.0);
                let mut now = 0.0;
                while now < 1.5 {
                    let s = m.shape(now);
                    assert!(
                        panel::MARGIN + s.pw < panel::WINDOW_WIDTH - 8.0,
                        "{from:?}->{to:?} width {}",
                        s.pw
                    );
                    assert!(
                        panel::TOP + s.ph < panel::WINDOW_HEIGHT - 8.0,
                        "{from:?}->{to:?} height {}",
                        s.ph
                    );
                    assert!(s.ph > -8.0);
                    now += 0.004;
                }
            }
        }
    }
}
