//! The moving measurements, as compositor properties driven by springs.
//!
//! One `Motion` is shared by every bar and panel window. Their geometry is
//! bound to it by expressions (`m.AW`, `m.PH`, ...), so starting one spring
//! here moves every monitor's bar in step, inside the system compositor.

use std::cell::RefCell;

use island_core::{Morph, SpringCmd, PROP_COUNT, PROP_NAMES};
use windows::core::{Interface, Result};
use windows::UI::Composition::{
    CompositionObject, CompositionPropertySet, Compositor, SpringScalarNaturalMotionAnimation,
};

use crate::anim::{h, start_spring, step_scalar};

pub struct Motion {
    c: Compositor,
    props: CompositionPropertySet,
    springs: Vec<SpringScalarNaturalMotionAnimation>,
    last_targets: RefCell<[f32; PROP_COUNT]>,
}

impl Motion {
    pub fn new(c: &Compositor, initial: Morph) -> Result<Self> {
        let props = c.CreatePropertySet()?;
        let start = initial.as_array();
        for (name, value) in PROP_NAMES.iter().zip(start) {
            props.InsertScalar(&h(name), value)?;
        }
        let springs = (0..PROP_COUNT)
            .map(|_| c.CreateSpringScalarAnimation())
            .collect::<Result<Vec<_>>>()?;
        Ok(Self {
            c: c.clone(),
            props,
            springs,
            last_targets: RefCell::new(start),
        })
    }

    pub fn compositor(&self) -> &Compositor {
        &self.c
    }

    /// Bind `object.property` to an expression in which `m` is this motion,
    /// e.g. `"Vector2(m.AW, 24)"`.
    pub fn bind(&self, object: &impl Interface, property: &str, expression: &str) -> Result<()> {
        let e = self
            .c
            .CreateExpressionAnimationWithExpression(&h(expression))?;
        e.SetReferenceParameter(&h("m"), &self.props)?;
        object
            .cast::<CompositionObject>()?
            .StartAnimation(&h(property), &e)
    }

    /// Start the springs. Runs in the compositor from here on.
    pub fn morph_to(&self, cmds: &[SpringCmd]) -> Result<()> {
        let props: CompositionObject = self.props.cast()?;
        let mut last = self.last_targets.borrow_mut();
        for cmd in cmds {
            let i = cmd.prop;
            // Nothing to do for a property already resting on its target.
            if last[i] == cmd.target && cmd.initial_velocity.abs() < 0.01 {
                continue;
            }
            last[i] = cmd.target;
            start_spring(
                &self.springs[i],
                &props,
                PROP_NAMES[i],
                cmd.target,
                cmd.initial_velocity,
                cmd.params.damping_ratio,
                cmd.params.period,
            )?;
        }
        Ok(())
    }

    /// Reduced motion: jump to `target` after `wait` seconds (while the
    /// scenes are faded out).
    pub fn step_to(&self, target: Morph, wait: f32) -> Result<()> {
        let props: CompositionObject = self.props.cast()?;
        let mut last = self.last_targets.borrow_mut();
        for (i, value) in target.as_array().into_iter().enumerate() {
            last[i] = value;
            step_scalar(&self.c, &props, PROP_NAMES[i], value, wait)?;
        }
        Ok(())
    }
}
