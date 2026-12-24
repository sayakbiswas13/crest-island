//! Closed-form damped spring.
//!
//! The compositor runs the visible spring; this is the CPU-side mirror of the
//! same motion. It exists so that, at any instant, we know the value (for hit
//! testing) and the velocity (to hand to the next animation when a transition
//! is interrupted).

use std::f64::consts::TAU;

/// Spring shape, in the same terms the Windows compositor uses.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpringParams {
    /// 1.0 is critically damped (no overshoot); below 1.0 overshoots.
    pub damping_ratio: f32,
    /// Undamped natural period in seconds.
    pub period: f32,
}

impl SpringParams {
    pub const fn new(damping_ratio: f32, period: f32) -> Self {
        Self {
            damping_ratio,
            period,
        }
    }

    /// Same spring, played `factor` times slower.
    pub fn slowed(self, factor: f32) -> Self {
        Self {
            damping_ratio: self.damping_ratio,
            period: self.period * factor,
        }
    }

    fn omega0(self) -> f64 {
        TAU / f64::from(self.period.max(1e-4))
    }

    fn zeta(self) -> f64 {
        f64::from(self.damping_ratio.max(0.01))
    }
}

/// One animated scalar.
#[derive(Clone, Copy, Debug)]
pub struct Spring {
    target: f64,
    /// Displacement from target at `t0`.
    x0: f64,
    /// Velocity at `t0`, units per second.
    v0: f64,
    t0: f64,
    params: SpringParams,
}

impl Spring {
    pub fn at_rest(value: f32) -> Self {
        Self {
            target: f64::from(value),
            x0: 0.0,
            v0: 0.0,
            t0: 0.0,
            params: SpringParams::new(1.0, 0.25),
        }
    }

    pub fn target(&self) -> f32 {
        self.target as f32
    }

    /// Displacement from target and velocity at `now`.
    fn state(&self, now: f64) -> (f64, f64) {
        let t = (now - self.t0).max(0.0);
        let (x0, v0) = (self.x0, self.v0);
        if x0 == 0.0 && v0 == 0.0 {
            return (0.0, 0.0);
        }
        let w0 = self.params.omega0();
        let z = self.params.zeta();
        if (z - 1.0).abs() < 1e-4 {
            let e = (-w0 * t).exp();
            let b = v0 + w0 * x0;
            (e * (x0 + b * t), e * (v0 - w0 * b * t))
        } else if z < 1.0 {
            let a = z * w0;
            let wd = w0 * (1.0 - z * z).sqrt();
            let e = (-a * t).exp();
            let (s, c) = (wd * t).sin_cos();
            let b = (v0 + a * x0) / wd;
            (
                e * (x0 * c + b * s),
                e * (v0 * c - ((a * v0 + w0 * w0 * x0) / wd) * s),
            )
        } else {
            let root = (z * z - 1.0).sqrt();
            let r1 = -w0 * (z - root);
            let r2 = -w0 * (z + root);
            let c1 = (v0 - r2 * x0) / (r1 - r2);
            let c2 = x0 - c1;
            let (e1, e2) = ((r1 * t).exp(), (r2 * t).exp());
            (c1 * e1 + c2 * e2, c1 * r1 * e1 + c2 * r2 * e2)
        }
    }

    pub fn value(&self, now: f64) -> f32 {
        (self.target + self.state(now).0) as f32
    }

    /// Units per second.
    pub fn velocity(&self, now: f64) -> f32 {
        self.state(now).1 as f32
    }

    /// Aim at a new target, keeping the current value and velocity.
    /// Returns the velocity carried into the new motion.
    pub fn retarget(&mut self, target: f32, params: SpringParams, now: f64) -> f32 {
        let (x, v) = self.state(now);
        let value = self.target + x;
        self.target = f64::from(target);
        self.x0 = value - self.target;
        self.v0 = v;
        self.t0 = now;
        self.params = params;
        v as f32
    }

    /// Jump to a value with no motion.
    pub fn snap(&mut self, value: f32, now: f64) {
        self.target = f64::from(value);
        self.x0 = 0.0;
        self.v0 = 0.0;
        self.t0 = now;
    }

    /// Time (absolute) after which the value stays within `eps` of the target.
    pub fn settle_time(&self, eps: f32) -> f64 {
        let eps = f64::from(eps.max(1e-4));
        if self.x0.abs() < eps && self.v0.abs() < eps {
            return self.t0;
        }
        // Scan backwards for the last sample outside the band. 4 ms steps over
        // up to 30 s (slow-motion springs are long) is ~7500 cheap evaluations
        // and runs once per transition, never per frame.
        const STEP: f64 = 0.004;
        const MAX_STEPS: u32 = 7500;
        let mut last_outside = 0u32;
        for i in 0..=MAX_STEPS {
            let (x, _) = self.state(self.t0 + f64::from(i) * STEP);
            if x.abs() > eps {
                last_outside = i;
            }
        }
        self.t0 + f64::from(last_outside + 1) * STEP
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXPAND: SpringParams = SpringParams::new(0.75, 0.36);
    const COLLAPSE: SpringParams = SpringParams::new(1.0, 0.27);

    fn moving(from: f32, to: f32, p: SpringParams) -> Spring {
        let mut s = Spring::at_rest(from);
        s.retarget(to, p, 0.0);
        s
    }

    #[test]
    fn starts_at_origin_and_ends_at_target() {
        for p in [EXPAND, COLLAPSE, SpringParams::new(1.6, 0.3)] {
            let s = moving(100.0, 380.0, p);
            assert!((s.value(0.0) - 100.0).abs() < 1e-3);
            assert!(s.velocity(0.0).abs() < 1e-3);
            assert!((s.value(5.0) - 380.0).abs() < 1e-3, "{p:?}");
            assert!(s.velocity(5.0).abs() < 1e-3);
        }
    }

    #[test]
    fn critical_and_over_damped_never_overshoot() {
        for p in [COLLAPSE, SpringParams::new(1.5, 0.3)] {
            let s = moving(380.0, 100.0, p);
            let mut t = 0.0;
            while t < 3.0 {
                assert!(s.value(t) >= 100.0 - 1e-3, "{p:?} at {t}");
                t += 0.001;
            }
        }
    }

    #[test]
    fn underdamped_overshoot_matches_theory() {
        let s = moving(0.0, 100.0, EXPAND);
        let mut peak = 0.0f32;
        let mut t = 0.0;
        while t < 3.0 {
            peak = peak.max(s.value(t));
            t += 0.0005;
        }
        let z = f64::from(EXPAND.damping_ratio);
        let expected = 100.0 * (1.0 + (-std::f64::consts::PI * z / (1.0 - z * z).sqrt()).exp());
        assert!(
            (f64::from(peak) - expected).abs() < 0.05,
            "peak {peak} expected {expected}"
        );
    }

    #[test]
    fn velocity_is_the_derivative_of_value() {
        for p in [EXPAND, COLLAPSE, SpringParams::new(1.4, 0.3)] {
            let mut s = moving(0.0, 200.0, p);
            s.retarget(-50.0, p, 0.07);
            for i in 1..60 {
                let t = 0.07 + f64::from(i) * 0.01;
                let h = 1e-5;
                let numeric = (f64::from(s.value(t + h)) - f64::from(s.value(t - h))) / (2.0 * h);
                let analytic = f64::from(s.velocity(t));
                assert!(
                    (numeric - analytic).abs() < 2.0 + analytic.abs() * 0.02,
                    "{p:?} t={t} numeric={numeric} analytic={analytic}"
                );
            }
        }
    }

    #[test]
    fn interruption_keeps_value_and_velocity() {
        let mut s = moving(100.0, 380.0, EXPAND);
        for (i, target) in [120.0, 380.0, 96.0, 220.0, 380.0].into_iter().enumerate() {
            let t = 0.05 + i as f64 * 0.045;
            let (before_x, before_v) = (s.value(t), s.velocity(t));
            let carried = s.retarget(target, if target > before_x { EXPAND } else { COLLAPSE }, t);
            assert!((s.value(t) - before_x).abs() < 1e-3, "value jumped");
            assert!((s.velocity(t) - before_v).abs() < 1e-2, "velocity jumped");
            assert!((carried - before_v).abs() < 1e-3);
        }
    }

    #[test]
    fn retarget_at_rest_to_same_value_stays_put() {
        let mut s = Spring::at_rest(36.0);
        s.retarget(36.0, EXPAND, 1.0);
        assert_eq!(s.value(1.2), 36.0);
        assert_eq!(s.settle_time(0.25), 1.0);
    }

    #[test]
    fn settle_time_bounds_the_motion() {
        for p in [EXPAND, COLLAPSE, EXPAND.slowed(10.0)] {
            let s = moving(100.0, 380.0, p);
            let done = s.settle_time(0.25);
            assert!(done > 0.1 && done < 25.0, "{p:?} {done}");
            let mut t = done;
            while t < done + 2.0 {
                assert!((s.value(t) - 380.0).abs() <= 0.26, "{p:?} at {t}");
                t += 0.003;
            }
        }
    }

    #[test]
    fn starting_values_land_near_the_requested_durations() {
        // Expand ~350 ms, collapse ~280 ms (to within 1 % of the travel).
        let e = moving(0.0, 100.0, EXPAND).settle_time(1.0);
        let c = moving(100.0, 0.0, COLLAPSE).settle_time(1.0);
        assert!((0.25..=0.45).contains(&e), "expand settles in {e}");
        assert!((0.22..=0.34).contains(&c), "collapse settles in {c}");
    }

    #[test]
    fn slowed_spring_is_the_same_curve_stretched() {
        let a = moving(0.0, 100.0, EXPAND);
        let b = moving(0.0, 100.0, EXPAND.slowed(10.0));
        for i in 0..50 {
            let t = f64::from(i) * 0.01;
            assert!((a.value(t) - b.value(t * 10.0)).abs() < 1e-2);
        }
    }
}
