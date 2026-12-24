//! Direct2D effect descriptions for `CompositionEffectBrush`.
//!
//! The compositor does not take Direct2D effects directly. It takes an object
//! implementing `IGraphicsEffect` + `IGraphicsEffectD2D1Interop` that names a
//! built-in D2D effect and lists its property values. Win2D normally provides
//! these; this is the same contract implemented directly.
//! <https://learn.microsoft.com/windows/win32/api/windows.graphics.effects.interop/nn-windows-graphics-effects-interop-igraphicseffectd2d1interop>

use std::sync::Mutex;

use windows::core::{implement, AgileReference, Interface, Result, GUID, HSTRING, PCWSTR};
use windows::Foundation::{IPropertyValue, PropertyValue};
use windows::Graphics::Effects::{
    IGraphicsEffect, IGraphicsEffectSource, IGraphicsEffectSource_Impl, IGraphicsEffect_Impl,
};
use windows::Win32::Foundation::{E_BOUNDS, E_INVALIDARG, E_POINTER};
use windows::Win32::System::WinRT::Graphics::Direct2D::{
    IGraphicsEffectD2D1Interop, IGraphicsEffectD2D1Interop_Impl, GRAPHICS_EFFECT_PROPERTY_MAPPING,
    GRAPHICS_EFFECT_PROPERTY_MAPPING_DIRECT,
};

/// CLSID_D2D1GaussianBlur
const GAUSSIAN_BLUR: GUID = GUID::from_u128(0x1feb6d69_2fe6_4ac9_8c58_1d7f93e7a6a5);
/// CLSID_D2D1ColorMatrix
const COLOR_MATRIX: GUID = GUID::from_u128(0x921f03d6_641c_47df_852d_b4bb6153ae11);

/// Property values are kept as plain data (COM implementations must be
/// `Send + Sync`) and boxed into `IPropertyValue` when the compositor asks.
enum Value {
    Single(f32),
    UInt32(u32),
    Boolean(bool),
    SingleArray(Vec<f32>),
}

struct Prop {
    name: &'static str,
    value: Value,
}

#[implement(IGraphicsEffect, IGraphicsEffectSource, IGraphicsEffectD2D1Interop)]
struct D2DEffect {
    id: GUID,
    name: Mutex<String>,
    props: Vec<Prop>,
    sources: Vec<AgileReference<IGraphicsEffectSource>>,
}

impl IGraphicsEffectSource_Impl for D2DEffect_Impl {}

impl IGraphicsEffect_Impl for D2DEffect_Impl {
    fn Name(&self) -> Result<HSTRING> {
        Ok(HSTRING::from(
            self.name.lock().map_err(|_| E_INVALIDARG)?.as_str(),
        ))
    }

    fn SetName(&self, name: &HSTRING) -> Result<()> {
        *self.name.lock().map_err(|_| E_INVALIDARG)? = name.to_string_lossy();
        Ok(())
    }
}

impl IGraphicsEffectD2D1Interop_Impl for D2DEffect_Impl {
    fn GetEffectId(&self) -> Result<GUID> {
        Ok(self.id)
    }

    fn GetNamedPropertyMapping(
        &self,
        name: &PCWSTR,
        index: *mut u32,
        mapping: *mut GRAPHICS_EFFECT_PROPERTY_MAPPING,
    ) -> Result<()> {
        if name.is_null() || index.is_null() || mapping.is_null() {
            return Err(E_POINTER.into());
        }
        // SAFETY: the compositor passes a valid, null-terminated string and
        // valid out pointers; all three were null-checked above.
        let wanted = unsafe { name.to_string() }.map_err(|_| E_INVALIDARG)?;
        match self.props.iter().position(|p| p.name == wanted) {
            Some(i) => unsafe {
                *index = i as u32;
                *mapping = GRAPHICS_EFFECT_PROPERTY_MAPPING_DIRECT;
                Ok(())
            },
            None => Err(E_INVALIDARG.into()),
        }
    }

    fn GetPropertyCount(&self) -> Result<u32> {
        Ok(self.props.len() as u32)
    }

    fn GetProperty(&self, index: u32) -> Result<IPropertyValue> {
        let boxed = match &self.props.get(index as usize).ok_or(E_BOUNDS)?.value {
            Value::Single(v) => PropertyValue::CreateSingle(*v)?,
            Value::UInt32(v) => PropertyValue::CreateUInt32(*v)?,
            Value::Boolean(v) => PropertyValue::CreateBoolean(*v)?,
            Value::SingleArray(v) => PropertyValue::CreateSingleArray(v)?,
        };
        boxed.cast()
    }

    fn GetSource(&self, index: u32) -> Result<IGraphicsEffectSource> {
        self.sources.get(index as usize).ok_or(E_BOUNDS)?.resolve()
    }

    fn GetSourceCount(&self) -> Result<u32> {
        Ok(self.sources.len() as u32)
    }
}

/// Gaussian blur. `sigma` is the standard deviation in source pixels.
/// Property order follows `D2D1_GAUSSIANBLUR_PROP`. The animatable property
/// is `"<name>.BlurAmount"`.
pub fn gaussian_blur(
    name: &str,
    sigma: f32,
    source: IGraphicsEffectSource,
) -> Result<IGraphicsEffect> {
    let effect = D2DEffect {
        id: GAUSSIAN_BLUR,
        name: Mutex::new(name.to_owned()),
        props: vec![
            Prop {
                name: "BlurAmount",
                value: Value::Single(sigma),
            },
            // D2D1_GAUSSIANBLUR_OPTIMIZATION_BALANCED
            Prop {
                name: "Optimization",
                value: Value::UInt32(1),
            },
            // D2D1_BORDER_MODE_SOFT: pixels outside the source are transparent.
            Prop {
                name: "BorderMode",
                value: Value::UInt32(0),
            },
        ],
        sources: vec![AgileReference::new(&source)?],
    };
    Ok(effect.into())
}

/// Colour matrix. `matrix` is 5 rows of 4 (R, G, B, A, offset), row-major, as
/// in `D2D1_MATRIX_5X4_F`. Output is clamped to 0..1.
/// Property order follows `D2D1_COLORMATRIX_PROP`.
pub fn color_matrix(
    name: &str,
    matrix: [f32; 20],
    source: IGraphicsEffectSource,
) -> Result<IGraphicsEffect> {
    let effect = D2DEffect {
        id: COLOR_MATRIX,
        name: Mutex::new(name.to_owned()),
        props: vec![
            Prop {
                name: "ColorMatrix",
                value: Value::SingleArray(matrix.to_vec()),
            },
            // D2D1_COLORMATRIX_ALPHA_MODE_STRAIGHT: the matrix sees and returns
            // premultiplied values untouched. See `threshold_matrix`.
            Prop {
                name: "AlphaMode",
                value: Value::UInt32(2),
            },
            Prop {
                name: "ClampOutput",
                value: Value::Boolean(true),
            },
        ],
        sources: vec![AgileReference::new(&source)?],
    };
    Ok(effect.into())
}

/// Matrix that turns a blurred shape back into a crisp one in a flat colour.
///
/// Blurring a shape and then applying this is what makes two nearby shapes
/// join with a liquid neck: their blurred alpha adds up between them.
///
/// - `alpha' = gain * (alpha - threshold) + 0.5`, saturating at 0 and 1.
/// - colour (premultiplied) ramps from zero where `alpha'` reaches 0 up to
///   `rgb` where the blurred alpha reaches `full_at`.
///
/// Use with [`color_matrix`], which runs it in straight-alpha mode. Measured
/// on Windows 11 build 26300: `ClampOutput` does not clamp alpha before the
/// effect premultiplies, so the documented "premultiplied" mode multiplies
/// colour by an alpha of 5 or more and blows out to white. This form never
/// asks for a value above `rgb` inside the visible ring and relies only on
/// the output saturating to 0..1, which holds either way.
pub fn threshold_matrix(rgb: [f32; 3], threshold: f32, gain: f32, full_at: f32) -> [f32; 20] {
    let zero_at = threshold - 0.5 / gain;
    let k = 1.0 / (full_at - zero_at).max(1e-3);
    let mut m = [0.0f32; 20];
    for c in 0..3 {
        m[3 * 4 + c] = rgb[c] * k; // alpha row -> colour column
        m[4 * 4 + c] = -rgb[c] * k * zero_at; // offset row
    }
    m[3 * 4 + 3] = gain;
    m[4 * 4 + 3] = 0.5 - gain * threshold;
    m
}

/// First half of a two-stage threshold: alpha only, colour zero.
/// `alpha' = gain * (alpha - threshold) + 0.5`, saturated by `ClampOutput`
/// before the next effect sees it.
pub fn mask_matrix(threshold: f32, gain: f32) -> [f32; 20] {
    let mut m = [0.0f32; 20];
    m[3 * 4 + 3] = gain;
    m[4 * 4 + 3] = 0.5 - gain * threshold;
    m
}

/// Second half: paint the (already crisp) mask one flat premultiplied colour.
pub fn tint_matrix(rgb: [f32; 3]) -> [f32; 20] {
    let mut m = [0.0f32; 20];
    for c in 0..3 {
        m[3 * 4 + c] = rgb[c];
    }
    m[3 * 4 + 3] = 1.0;
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    /// (premultiplied red, alpha) for a blurred input alpha, as the output
    /// stage saturates it.
    fn out(m: &[f32; 20], a: f32) -> (f32, f32) {
        (
            (a * m[12] + m[16]).clamp(0.0, 1.0),
            (a * m[15] + m[19]).clamp(0.0, 1.0),
        )
    }

    #[test]
    fn threshold_matrix_is_half_at_threshold_and_saturates_either_side() {
        let m = threshold_matrix([0.2, 0.3, 0.4], 0.6, 12.0, 1.0);
        assert!((out(&m, 0.6).1 - 0.5).abs() < 1e-5);
        assert_eq!(out(&m, 0.4).1, 0.0);
        assert_eq!(out(&m, 0.8).1, 1.0);
        // No colour comes from the source's own colour channels.
        assert!(m[..12].iter().all(|v| *v == 0.0));
    }

    #[test]
    fn colour_is_zero_outside_exact_inside_and_never_brighter_than_asked() {
        let m = threshold_matrix([0.2, 0.3, 0.4], 0.6, 12.0, 1.0);
        // Nothing is added where the shape is invisible (no halo).
        for a in [0.0, 0.2, 0.5, 0.55] {
            assert_eq!(out(&m, a), (0.0, 0.0), "at {a}");
        }
        // Solid interior is exactly the colour asked for.
        assert!((out(&m, 1.0).0 - 0.2).abs() < 1e-5);
        let mut a = 0.0;
        while a <= 1.0 {
            assert!(out(&m, a).0 <= 0.2 + 1e-5);
            a += 0.01;
        }
    }

    #[test]
    fn edge_layer_reaches_full_colour_where_the_fill_begins() {
        let m = threshold_matrix([0.2, 0.2, 0.2], 0.5, 11.0, 0.59);
        assert!((out(&m, 0.59).0 - 0.2).abs() < 1e-4);
        assert!(out(&m, 0.5).0 > 0.05);
    }

    #[test]
    fn two_stage_threshold_gives_a_flat_premultiplied_colour() {
        let mask = mask_matrix(0.6, 12.0);
        let tint = tint_matrix([0.2, 0.3, 0.4]);
        for (a, want) in [(0.0, 0.0), (0.5, 0.0), (0.6, 0.5), (0.7, 1.0), (1.0, 1.0)] {
            let alpha = (a * mask[15] + mask[19]).clamp(0.0, 1.0);
            assert!((alpha - want).abs() < 1e-5, "alpha at {a}");
            let red = alpha * tint[12];
            assert!((red - 0.2 * want).abs() < 1e-5);
            assert_eq!(alpha * tint[15], alpha);
        }
    }
}
