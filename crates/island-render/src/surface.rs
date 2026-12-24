//! Building blocks shared by the bar and the panel: drawn layers that can be
//! redrawn at a new scale or after device loss, content groups that fade in
//! behind the shape, and the liquid outline.

use std::rc::Rc;

use island_core::Tuning;
use windows::core::{Interface, Result};
use windows::Graphics::Effects::IGraphicsEffectSource;
use windows::UI::Color;
use windows::UI::Composition::{
    CompositionDrawingSurface, CompositionEffectBrush, CompositionEffectSourceParameter,
    CompositionObject, CompositionStretch, CompositionSurfaceBrush, Compositor, ContainerVisual,
    SpriteVisual, Visual,
};
use windows_numerics::{Vector2, Vector3};

use crate::anim::{h, step_scalar, tween_scalar, tween_vec3, uniform_scale};
use crate::effects::{color_matrix, gaussian_blur, mask_matrix, tint_matrix};
use crate::gfx::{Gfx, Painter};
use crate::theme::Rgba;

/// Scale of a content group while it is hidden; it grows to 1.0 as it fades in.
pub const HIDDEN_SCALE: f32 = 0.92;

pub fn co(x: &impl Interface) -> Result<CompositionObject> {
    x.cast()
}

pub fn color(c: Rgba) -> Color {
    let b = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    Color {
        A: b(c.a),
        R: b(c.r),
        G: b(c.g),
        B: b(c.b),
    }
}

pub fn v2(x: f32, y: f32) -> Vector2 {
    Vector2 { x, y }
}

pub fn v3(x: f32, y: f32) -> Vector3 {
    Vector3 { x, y, z: 0.0 }
}

type PaintFn = Box<dyn Fn(&Painter) -> Result<()>>;

struct Layer {
    surface: CompositionDrawingSurface,
    visual: SpriteVisual,
    w: f32,
    h: f32,
    paint: PaintFn,
    /// Set up by the first [`Layers::redraw_fade`].
    fade: Option<Fade>,
}

/// Two sprites inside a layer's visual that trade places so a redraw can
/// cross-fade: `front` shows the layer's current surface, `back` the other.
struct Fade {
    other: CompositionDrawingSurface,
    front: SpriteVisual,
    back: SpriteVisual,
}

/// Drawn surfaces plus the recipe to draw each again.
pub struct Layers {
    gfx: Rc<Gfx>,
    c: Compositor,
    scale: f32,
    layers: Vec<Layer>,
}

impl Layers {
    pub fn new(gfx: &Rc<Gfx>, c: &Compositor, scale: f32) -> Self {
        Self {
            gfx: gfx.clone(),
            c: c.clone(),
            scale,
            layers: Vec::new(),
        }
    }

    pub fn gfx(&self) -> &Gfx {
        &self.gfx
    }

    pub fn len(&self) -> usize {
        self.layers.len()
    }

    pub fn is_empty(&self) -> bool {
        self.layers.is_empty()
    }

    /// Draw `paint` into a new `w` x `h` DIP surface placed at (x, y) in
    /// `parent`. Returns the layer's index (for [`Layers::redraw_one`]).
    pub fn add(
        &mut self,
        parent: &ContainerVisual,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        paint: impl Fn(&Painter) -> Result<()> + 'static,
    ) -> Result<usize> {
        let (wp, hp) = (
            (w * self.scale).ceil() as i32,
            (h * self.scale).ceil() as i32,
        );
        let surface = self.gfx.create_surface(wp, hp)?;
        let brush = self.c.CreateSurfaceBrushWithSurface(&surface)?;
        brush.SetStretch(CompositionStretch::Fill)?;
        let visual = self.c.CreateSpriteVisual()?;
        // Size the sprite to the surface exactly so pixels map 1:1.
        visual.SetSize(v2(wp as f32 / self.scale, hp as f32 / self.scale))?;
        visual.SetOffset(v3(x, y))?;
        visual.SetBrush(&brush)?;
        visual.SetIsPixelSnappingEnabled(true)?;
        parent.Children()?.InsertAtTop(&visual)?;
        let paint: PaintFn = Box::new(paint);
        self.gfx.draw(&surface, self.scale, &*paint)?;
        self.layers.push(Layer {
            surface,
            visual,
            w,
            h,
            paint,
            fade: None,
        });
        Ok(self.layers.len() - 1)
    }

    pub fn visual(&self, index: usize) -> &SpriteVisual {
        &self.layers[index].visual
    }

    pub fn set_scale(&mut self, scale: f32) -> Result<()> {
        self.scale = scale;
        for layer in &self.layers {
            let (wp, hp) = (
                (layer.w * scale).ceil() as i32,
                (layer.h * scale).ceil() as i32,
            );
            self.gfx.resize_surface(&layer.surface, wp, hp)?;
            let size = v2(wp as f32 / scale, hp as f32 / scale);
            layer.visual.SetSize(size)?;
            if let Some(fade) = &layer.fade {
                self.gfx.resize_surface(&fade.other, wp, hp)?;
                fade.front.SetSize(size)?;
                fade.back.SetSize(size)?;
            }
        }
        self.redraw()
    }

    pub fn redraw(&self) -> Result<()> {
        for layer in &self.layers {
            self.gfx.draw(&layer.surface, self.scale, &*layer.paint)?;
        }
        Ok(())
    }

    pub fn redraw_one(&self, index: usize) -> Result<()> {
        let layer = &self.layers[index];
        self.gfx.draw(&layer.surface, self.scale, &*layer.paint)
    }

    /// Draw a layer again and cross-fade from what it showed to the new
    /// drawing over `time` seconds, so a change of state does not snap.
    /// The new drawing goes to a second surface; the two fade past each
    /// other inside the layer's own visual, which keeps its place, opacity
    /// and any animation its owner gave it.
    pub fn redraw_fade(&mut self, index: usize, time: f32) -> Result<()> {
        let layer = &mut self.layers[index];
        if layer.fade.is_none() {
            let size = layer.visual.Size()?;
            let (wp, hp) = (
                (layer.w * self.scale).ceil() as i32,
                (layer.h * self.scale).ceil() as i32,
            );
            let other = self.gfx.create_surface(wp, hp)?;
            let sprite =
                |surface: &CompositionDrawingSurface, opacity: f32| -> Result<SpriteVisual> {
                    let brush = self.c.CreateSurfaceBrushWithSurface(surface)?;
                    brush.SetStretch(CompositionStretch::Fill)?;
                    let visual = self.c.CreateSpriteVisual()?;
                    visual.SetSize(size)?;
                    visual.SetBrush(&brush)?;
                    visual.SetIsPixelSnappingEnabled(true)?;
                    visual.SetOpacity(opacity)?;
                    layer.visual.Children()?.InsertAtTop(&visual)?;
                    Ok(visual)
                };
            let front = sprite(&layer.surface, 1.0)?;
            let back = sprite(&other, 0.0)?;
            // The two sprites now do the showing.
            layer.visual.SetBrush(None)?;
            layer.fade = Some(Fade { other, front, back });
        }
        let Some(fade) = &mut layer.fade else {
            return Ok(());
        };
        std::mem::swap(&mut layer.surface, &mut fade.other);
        std::mem::swap(&mut fade.front, &mut fade.back);
        self.gfx.draw(&layer.surface, self.scale, &*layer.paint)?;
        layer.visual.Children()?.Remove(&fade.front)?;
        layer.visual.Children()?.InsertAtTop(&fade.front)?;
        tween_scalar(&self.c, &co(&fade.front)?, "Opacity", 1.0, time, 0.0)?;
        tween_scalar(&self.c, &co(&fade.back)?, "Opacity", 0.0, time, 0.0)
    }
}

/// A set of content that appears and disappears together.
pub struct Group {
    pub visual: ContainerVisual,
    shown: bool,
}

impl Group {
    /// `center` is the point the group scales around as it arrives.
    pub fn new(
        c: &Compositor,
        parent: &ContainerVisual,
        center: (f32, f32),
        shown: bool,
    ) -> Result<Self> {
        let visual = c.CreateContainerVisual()?;
        visual.SetCenterPoint(v3(center.0, center.1))?;
        visual.SetOpacity(if shown { 1.0 } else { 0.0 })?;
        visual.SetScale(uniform_scale(if shown { 1.0 } else { HIDDEN_SCALE }))?;
        parent.Children()?.InsertAtTop(&visual)?;
        Ok(Self { visual, shown })
    }

    /// Content follows the shape: it waits `content_delay`, then fades and
    /// scales in; it leaves at once and faster.
    pub fn show(&mut self, c: &Compositor, on: bool, tuning: &Tuning) -> Result<()> {
        if self.shown == on {
            return Ok(());
        }
        self.shown = on;
        let ts = tuning.time_scale;
        let o = co(&self.visual)?;
        if tuning.reduced_motion {
            self.visual.SetScale(uniform_scale(1.0))?;
            step_scalar(
                c,
                &o,
                "Opacity",
                if on { 1.0 } else { 0.0 },
                Tuning::REDUCED_FADE * ts,
            )
        } else if on {
            let wait = tuning.content_delay * ts;
            tween_scalar(c, &o, "Opacity", 1.0, tuning.content_in * ts, wait)?;
            tween_vec3(
                c,
                &o,
                "Scale",
                uniform_scale(1.0),
                tuning.content_in * ts,
                wait,
            )
        } else {
            tween_scalar(c, &o, "Opacity", 0.0, tuning.content_out * ts, 0.0)?;
            tween_vec3(
                c,
                &o,
                "Scale",
                uniform_scale(HIDDEN_SCALE),
                tuning.content_out * ts,
                0.0,
            )
        }
    }
}

/// Fade a visual out and back in over `2 * fade` seconds (reduced motion:
/// the shape changes at the midpoint, while nothing is visible).
pub fn blink(c: &Compositor, visual: &impl Interface, fade: f32) -> Result<()> {
    let a = c.CreateScalarKeyFrameAnimation()?;
    a.InsertKeyFrame(0.5, 0.0)?;
    a.InsertKeyFrame(1.0, 1.0)?;
    a.SetDuration(crate::anim::timespan(fade * 2.0))?;
    co(visual)?.StartAnimation(&h("Opacity"), &a)
}

fn threshold_brush(
    c: &Compositor,
    source: &CompositionSurfaceBrush,
    rgb: Rgba,
    threshold: f32,
    sigma_px: f32,
) -> Result<CompositionEffectBrush> {
    let input: IGraphicsEffectSource =
        CompositionEffectSourceParameter::Create(&h("src"))?.cast()?;
    let blur = gaussian_blur("blur", sigma_px, input)?;
    // A step edge blurred by sigma has slope 1/(sigma*sqrt(2*pi)) per pixel
    // at its centre; this gain turns that into a one-pixel antialiased edge.
    let gain = sigma_px * 2.5066;
    let mask = color_matrix("mask", mask_matrix(threshold, gain), blur.cast()?)?;
    let tint = color_matrix("tint", tint_matrix([rgb.r, rgb.g, rgb.b]), mask.cast()?)?;
    let brush = c.CreateEffectFactory(&tint)?.CreateBrush()?;
    brush.SetSourceParameter(&h("src"), source)?;
    Ok(brush)
}

/// Turn `shapes` (any visual, `w` x `h` DIPs) into a liquid outline: the
/// shapes are blurred and thresholded back to a crisp edge, so shapes that
/// come close join through a smooth neck. Drawn in `fill` with a one-DIP
/// `edge` highlight that follows the outline.
///
/// Fails if the effect cannot be created on this system; the caller then
/// shows the plain shapes instead so nothing is ever empty.
// One call builds the whole effect chain; grouping the numbers would hide them.
#[allow(clippy::too_many_arguments)]
pub fn liquid(
    c: &Compositor,
    shapes: &Visual,
    w: f32,
    h: f32,
    scale: f32,
    sigma: f32,
    edge: Rgba,
    fill: Rgba,
) -> Result<Visual> {
    let size_px = v2((w * scale).ceil(), (h * scale).ceil());

    // Render the shapes at physical resolution into an off-tree surface.
    let source_root = c.CreateContainerVisual()?;
    source_root.SetSize(size_px)?;
    shapes.SetScale(uniform_scale(scale))?;
    source_root.Children()?.InsertAtTop(shapes)?;
    let surface = c.CreateVisualSurface()?;
    surface.SetSourceVisual(&source_root)?;
    surface.SetSourceSize(size_px)?;
    let source = c.CreateSurfaceBrushWithSurface(&surface)?;
    source.SetStretch(CompositionStretch::None)?;
    source.SetHorizontalAlignmentRatio(0.0)?;
    source.SetVerticalAlignmentRatio(0.0)?;

    let sigma_px = sigma * scale;
    // The fill sits one DIP inside the edge colour: that sliver is the inner
    // highlight, and it follows the liquid outline exactly.
    let inset = 1.0 / (sigma * 2.5066);
    let edge = threshold_brush(c, &source, edge, 0.5, sigma_px)?;
    let fill = threshold_brush(c, &source, fill, 0.5 + inset, sigma_px)?;

    // Work in physical pixels inside this container, undoing the root scale.
    let holder = c.CreateContainerVisual()?;
    holder.SetSize(size_px)?;
    holder.SetScale(uniform_scale(1.0 / scale))?;
    for brush in [edge, fill] {
        let sprite = c.CreateSpriteVisual()?;
        sprite.SetSize(size_px)?;
        sprite.SetBrush(&brush)?;
        holder.Children()?.InsertAtTop(&sprite)?;
    }
    holder.cast()
}
