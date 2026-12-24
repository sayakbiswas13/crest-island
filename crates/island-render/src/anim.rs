//! Helpers that start compositor-driven animations. Once started these keep
//! running in the system compositor even if this process is busy.

use windows::core::{Result, HSTRING};
use windows::Foundation::IReference;
use windows::Foundation::TimeSpan;
use windows::UI::Composition::{
    CompositionEasingFunction, CompositionObject, Compositor, SpringScalarNaturalMotionAnimation,
};
use windows_numerics::{Vector2, Vector3};

pub fn timespan(seconds: f32) -> TimeSpan {
    // TimeSpan counts 100 ns ticks. Zero-length animations are rejected, so
    // never go below one millisecond.
    TimeSpan {
        duration: (f64::from(seconds.max(0.001)) * 1e7) as i64,
    }
}

pub fn delay(seconds: f32) -> TimeSpan {
    TimeSpan {
        duration: (f64::from(seconds.max(0.0)) * 1e7) as i64,
    }
}

pub fn h(s: &str) -> HSTRING {
    HSTRING::from(s)
}

/// Standard "arrive" curve for content: fast start, soft landing.
pub fn ease_out(c: &Compositor) -> Result<CompositionEasingFunction> {
    let f =
        c.CreateCubicBezierEasingFunction(Vector2 { x: 0.2, y: 0.0 }, Vector2 { x: 0.0, y: 1.0 })?;
    windows::core::Interface::cast(&f)
}

/// Configure and start a spring on a scalar property.
///
/// The initial value is deliberately not set: the animation then starts from
/// whatever the compositor is showing right now, so an interruption can never
/// jump. Only the velocity is carried over from the CPU-side mirror.
pub fn start_spring(
    spring: &SpringScalarNaturalMotionAnimation,
    object: &CompositionObject,
    property: &str,
    target: f32,
    initial_velocity: f32,
    damping_ratio: f32,
    period_seconds: f32,
) -> Result<()> {
    spring.SetFinalValue(&IReference::<f32>::from(target))?;
    spring.SetInitialVelocity(initial_velocity)?;
    spring.SetDampingRatio(damping_ratio)?;
    // `period_seconds` is the true oscillation period (2*pi/omega), as used by
    // island-core. Measured from screen pixels on Windows 11 build 26300, the
    // compositor's `Period` behaves as 1/omega instead: passing the true
    // period made every spring about 6.3x too slow. Hence the division.
    // `crest-island --selftest motion` re-checks this against the CPU mirror.
    spring.SetPeriod(timespan(period_seconds / std::f32::consts::TAU))?;
    object.StartAnimation(&h(property), spring)
}

/// Fade a scalar property to `to` from its current value.
pub fn tween_scalar(
    c: &Compositor,
    object: &CompositionObject,
    property: &str,
    to: f32,
    duration: f32,
    wait: f32,
) -> Result<()> {
    let a = c.CreateScalarKeyFrameAnimation()?;
    a.InsertKeyFrameWithEasingFunction(1.0, to, &ease_out(c)?)?;
    a.SetDuration(timespan(duration))?;
    a.SetDelayTime(delay(wait))?;
    object.StartAnimation(&h(property), &a)
}

/// Move a Vector3 property (scale, offset) to `to` from its current value.
pub fn tween_vec3(
    c: &Compositor,
    object: &CompositionObject,
    property: &str,
    to: Vector3,
    duration: f32,
    wait: f32,
) -> Result<()> {
    let a = c.CreateVector3KeyFrameAnimation()?;
    a.InsertKeyFrameWithEasingFunction(1.0, to, &ease_out(c)?)?;
    a.SetDuration(timespan(duration))?;
    a.SetDelayTime(delay(wait))?;
    object.StartAnimation(&h(property), &a)
}

/// Move a Vector2 property (a geometry's offset or size) to `to`.
pub fn tween_vec2(
    c: &Compositor,
    object: &CompositionObject,
    property: &str,
    to: Vector2,
    duration: f32,
) -> Result<()> {
    let a = c.CreateVector2KeyFrameAnimation()?;
    a.InsertKeyFrameWithEasingFunction(1.0, to, &ease_out(c)?)?;
    a.SetDuration(timespan(duration))?;
    object.StartAnimation(&h(property), &a)
}

/// Like [`tween_vec3`], along a cubic Bezier curve (x1, y1, x2, y2). A `y`
/// above 1 overshoots the target and settles back.
pub fn tween_vec3_curve(
    c: &Compositor,
    object: &CompositionObject,
    property: &str,
    to: Vector3,
    duration: f32,
    curve: (f32, f32, f32, f32),
) -> Result<()> {
    let ease = c.CreateCubicBezierEasingFunction(
        Vector2 {
            x: curve.0,
            y: curve.1,
        },
        Vector2 {
            x: curve.2,
            y: curve.3,
        },
    )?;
    let a = c.CreateVector3KeyFrameAnimation()?;
    a.InsertKeyFrameWithEasingFunction(1.0, to, &ease)?;
    a.SetDuration(timespan(duration))?;
    object.StartAnimation(&h(property), &a)
}

/// Hold the current value for `wait`, then jump to `to`. Used by reduced
/// motion, where the shape changes while the island is faded out.
pub fn step_scalar(
    c: &Compositor,
    object: &CompositionObject,
    property: &str,
    to: f32,
    wait: f32,
) -> Result<()> {
    let a = c.CreateScalarKeyFrameAnimation()?;
    a.InsertKeyFrame(1.0, to)?;
    a.SetDuration(timespan(0.001))?;
    a.SetDelayTime(delay(wait))?;
    object.StartAnimation(&h(property), &a)
}

pub fn uniform_scale(s: f32) -> Vector3 {
    Vector3 { x: s, y: s, z: 1.0 }
}
