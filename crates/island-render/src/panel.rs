//! The media panel that opens under the activity chip. It lives in its own window,
//! which never resizes: the panel shape animates inside it.
//!
//! ```text
//! root (scaled to the monitor DPI)
//! └─ fade (reduced-motion fade)
//!    └─ panel (opacity follows the first few DIPs of height)
//!       ├─ body with soft shadow, inner edge highlight
//!       └─ content, clipped to the body
//! ```

use std::cell::RefCell;
use std::rc::Rc;

use island_core::layout::panel as P;
use island_core::Tuning;
use windows::core::{Interface, Result};
use windows::UI::Color;
use windows::UI::Composition::{
    CompositionRoundedRectangleGeometry, Compositor, ContainerVisual, SpriteVisual, Visual,
};
use windows_numerics::Vector3;

use crate::anim::{tween_scalar, tween_vec2, tween_vec3, uniform_scale};
use crate::content::{clock_time, glyph, MediaView};
use crate::gfx::{Gfx, TextStyle};
use crate::motion::Motion;
use crate::surface::{blink, co, color, v2, v3, Group, Layers};
use crate::theme::Theme;

/// Previous, play / pause, next.
pub const BUTTON_COUNT: usize = 3;

const BUTTON_SIZE: f32 = 44.0;
const BUTTON_TOP: f32 = 108.0;
const BUTTON_CENTERS: [f32; BUTTON_COUNT] = [-56.0, 0.0, 56.0];

struct Button {
    holder: ContainerVisual,
    icon: ContainerVisual,
    hover: SpriteVisual,
    hovered: bool,
    pressed: bool,
}

pub struct PanelScene {
    c: Compositor,
    theme: Theme,
    scale: f32,
    root: ContainerVisual,
    /// Everything that fades and scales when the drop-down opens or closes.
    pop: ContainerVisual,
    /// Outline that reveals the drop-down, its full size, and the window x
    /// of the bar item it grows out of.
    reveal: windows::UI::Composition::CompositionRoundedRectangleGeometry,
    full: windows_numerics::Vector2,
    origin: f32,
    growing: bool,
    shown: bool,
    fade: ContainerVisual,
    layers: Layers,
    content: Group,
    buttons: Vec<Button>,
    play_icon: Option<SpriteVisual>,
    pause_icon: Option<SpriteVisual>,
    media: Rc<RefCell<MediaView>>,
    info_layer: usize,
}

/// Size of the opening a drop-down grows out of, under its bar item, DIPs.
const SEED: (f32, f32) = (72.0, 28.0);
/// Corner radius of the outline once it clears the shadow.
const FULL_RADIUS: f32 = P::RADIUS + P::MARGIN;

impl PanelScene {
    pub fn new(gfx: &Rc<Gfx>, motion: &Rc<Motion>, scale: f32, open: bool) -> Result<Self> {
        let c = motion.compositor().clone();
        let t = Theme::DARK;
        let size = v2(P::WINDOW_WIDTH, P::WINDOW_HEIGHT);
        let root = c.CreateContainerVisual()?;
        root.SetSize(size)?;
        root.SetScale(uniform_scale(scale))?;
        let fade = c.CreateContainerVisual()?;
        fade.SetSize(size)?;
        root.Children()?.InsertAtTop(&fade)?;
        let panel = c.CreateContainerVisual()?;
        panel.SetSize(size)?;
        fade.Children()?.InsertAtTop(&panel)?;
        // Hidden until shown.
        panel.SetOpacity(if open { 1.0 } else { 0.0 })?;
        // The drop-down is revealed by an outline that grows out of the bar
        // item above it. Only the outline moves: nothing inside is scaled.
        // A geometric clip, not a layer (see the note on `shade`).
        let reveal = c.CreateRoundedRectangleGeometry()?;
        let origin = size.x * 0.5;
        if open {
            reveal.SetSize(size)?;
            reveal.SetCornerRadius(v2(FULL_RADIUS, FULL_RADIUS))?;
        } else {
            reveal.SetOffset(v2(origin - SEED.0 * 0.5, P::TOP))?;
            reveal.SetSize(v2(SEED.0, SEED.1))?;
            reveal.SetCornerRadius(v2(SEED.1 * 0.5, SEED.1 * 0.5))?;
        }
        panel.SetClip(&c.CreateGeometricClipWithGeometry(&reveal)?)?;

        let clipped = c.CreateContainerVisual()?;
        clipped.SetSize(size)?;
        let content = Group::new(
            &c,
            &clipped,
            (P::MARGIN + P::OPEN_WIDTH * 0.5, P::TOP + 84.0),
            true,
        )?;
        let mut scene = Self {
            layers: Layers::new(gfx, &c, scale),
            c,
            theme: t,
            scale,
            root,
            fade,
            pop: panel.clone(),
            reveal,
            full: size,
            origin,
            growing: open,
            shown: open,
            content,
            buttons: Vec::new(),
            play_icon: None,
            pause_icon: None,
            media: Rc::new(RefCell::new(MediaView::default())),
            info_layer: 0,
        };

        // Glass: the blur and the veil, cut to the outline, with no shadow
        // and no edge line (the look of the dock). Solid otherwise.
        if crate::glass::enabled() {
            let glass = crate::glass::body(&scene.c, size, &scene.geometry(0.0)?)?;
            panel.Children()?.InsertAtTop(&glass)?;
        } else {
            // Body, with the shadow taken from its outline.
            let body = scene.c.CreateShapeVisual()?;
            body.SetSize(size)?;
            let shape = scene
                .c
                .CreateSpriteShapeWithGeometry(&scene.geometry(0.0)?)?;
            shape.SetFillBrush(&scene.c.CreateColorBrushWithColor(color(t.surface))?)?;
            body.Shapes()?.Append(&shape)?;
            // Soft shadow: stacked, slightly larger outlines, each very faint.
            // Plain shapes only. A LayerVisual with a DropShadow misdrew over
            // another composition-hosted window whenever something inside the
            // drop-down animated (see-through body, then black patches; seen on
            // screen).
            let shade = scene.c.CreateShapeVisual()?;
            shade.SetSize(size)?;
            shade.SetOffset(Vector3 {
                x: 0.0,
                y: 5.0,
                z: 0.0,
            })?;
            const RINGS: u8 = 8;
            for ring in (1..=RINGS).rev() {
                let outline = scene
                    .c
                    .CreateSpriteShapeWithGeometry(&scene.geometry(-2.0 * f32::from(ring))?)?;
                outline.SetFillBrush(&scene.c.CreateColorBrushWithColor(Color {
                    A: (255.0 * t.shadow_opacity / f32::from(RINGS) * 0.9) as u8,
                    R: 0,
                    G: 0,
                    B: 0,
                })?)?;
                shade.Shapes()?.Append(&outline)?;
            }
            panel.Children()?.InsertAtTop(&shade)?;
            panel.Children()?.InsertAtTop(&body)?;

            // Faint inner edge highlight, half a DIP inside the outline.
            let edge = scene.c.CreateShapeVisual()?;
            edge.SetSize(size)?;
            let stroke = scene
                .c
                .CreateSpriteShapeWithGeometry(&scene.geometry(0.5)?)?;
            stroke.SetStrokeBrush(&scene.c.CreateColorBrushWithColor(color(t.edge))?)?;
            stroke.SetStrokeThickness(1.0)?;
            edge.Shapes()?.Append(&stroke)?;
            panel.Children()?.InsertAtTop(&edge)?;
        }

        clipped.SetClip(
            &scene
                .c
                .CreateGeometricClipWithGeometry(&scene.geometry(0.0)?)?,
        )?;
        panel.Children()?.InsertAtTop(&clipped)?;
        scene.build_content()?;
        Ok(scene)
    }

    pub fn root(&self) -> Result<Visual> {
        self.root.cast()
    }

    /// The panel outline, shrunk by `inset` on every side.
    /// The drop-down's outline at full size, `inset` DIPs inside it.
    fn geometry(&self, inset: f32) -> Result<CompositionRoundedRectangleGeometry> {
        let g = self.c.CreateRoundedRectangleGeometry()?;
        let (d, r) = (inset * 2.0, P::RADIUS - inset);
        g.SetSize(v2(P::OPEN_WIDTH - d, P::OPEN_HEIGHT - d))?;
        g.SetCornerRadius(v2(r, r))?;
        g.SetOffset(v2(P::MARGIN + inset, P::TOP + inset))?;
        Ok(g)
    }

    fn build_content(&mut self) -> Result<()> {
        let t = self.theme;
        let a = self.c.CreateContainerVisual()?;
        a.SetOffset(v3(P::MARGIN, P::TOP))?;
        self.content.visual.Children()?.InsertAtTop(&a)?;

        // Artwork tile. Album art is not read yet; this is the app's own mark
        // for "media".
        self.layers.add(&a, 20.0, 20.0, 64.0, 64.0, move |p| {
            p.fill_round_rect(0.0, 0.0, 64.0, 64.0, 14.0, t.accent.with_alpha(0.16));
            p.stroke_round_rect(0.5, 0.5, 63.0, 63.0, 13.5, 1.0, t.accent.with_alpha(0.45));
            p.icon(glyph::MUSIC, 32.0, 32.0, 26.0, t.accent)
        })?;
        let title = TextStyle {
            size: 15.0,
            weight: 600,
            tabular: false,
        };
        let sub = TextStyle {
            size: 12.0,
            weight: 400,
            tabular: false,
        };
        let time = TextStyle {
            size: 11.0,
            weight: 500,
            tabular: true,
        };
        const INFO_W: f32 = 264.0;
        let media = self.media.clone();
        self.info_layer = self.layers.add(&a, 96.0, 20.0, INFO_W, 80.0, move |p| {
            let m = media.borrow();
            p.text(m.short(), 0.0, 0.0, title, INFO_W, t.text)?;
            p.text(&m.artist, 0.0, 22.0, sub, INFO_W, t.text_dim)?;
            // No bar for a player that reports no position.
            let Some((position, length)) = m.timeline else {
                return Ok(());
            };
            p.fill_round_rect(0.0, 50.0, INFO_W, 4.0, 2.0, t.text.with_alpha(0.14));
            let done = (position / length.max(1.0)).clamp(0.0, 1.0) as f32;
            p.fill_round_rect(0.0, 50.0, (INFO_W * done).max(4.0), 4.0, 2.0, t.accent);
            p.text(
                &clock_time(position),
                0.0,
                60.0,
                time,
                f32::INFINITY,
                t.text_dim,
            )?;
            let total = clock_time(length);
            let (w, _) = p.measure(&total, time)?;
            p.text(&total, INFO_W - w, 60.0, time, f32::INFINITY, t.text_dim)
        })?;

        let m = BUTTON_SIZE * 0.5;
        for (i, center) in BUTTON_CENTERS.into_iter().enumerate() {
            let holder = self.c.CreateContainerVisual()?;
            holder.SetSize(v2(BUTTON_SIZE, BUTTON_SIZE))?;
            holder.SetOffset(v3(P::OPEN_WIDTH * 0.5 + center - m, BUTTON_TOP))?;
            holder.SetCenterPoint(v3(m, m))?;
            a.Children()?.InsertAtTop(&holder)?;
            let hover = self
                .layers
                .add(&holder, 0.0, 0.0, BUTTON_SIZE, BUTTON_SIZE, move |p| {
                    p.fill_round_rect(
                        0.0,
                        0.0,
                        BUTTON_SIZE,
                        BUTTON_SIZE,
                        14.0,
                        t.text.with_alpha(0.10),
                    );
                    Ok(())
                })?;
            let hover = self.layers.visual(hover).clone();
            hover.SetOpacity(0.0)?;
            let icon = self.c.CreateContainerVisual()?;
            icon.SetSize(v2(BUTTON_SIZE, BUTTON_SIZE))?;
            holder.Children()?.InsertAtTop(&icon)?;
            let draw = |layers: &mut Layers, g: char, size: f32| -> Result<SpriteVisual> {
                let l = layers.add(&icon, 0.0, 0.0, BUTTON_SIZE, BUTTON_SIZE, move |p| {
                    p.icon(g, m, m, size, t.text)
                })?;
                Ok(layers.visual(l).clone())
            };
            if i == 1 {
                let play = draw(&mut self.layers, glyph::PLAY, 20.0)?;
                let pause = draw(&mut self.layers, glyph::PAUSE, 20.0)?;
                pause.SetOpacity(0.0)?;
                self.play_icon = Some(play);
                self.pause_icon = Some(pause);
            } else {
                let g = if i == 0 { glyph::PREVIOUS } else { glyph::NEXT };
                draw(&mut self.layers, g, 16.0)?;
            }
            self.buttons.push(Button {
                holder,
                icon,
                hover,
                hovered: false,
                pressed: false,
            });
        }
        Ok(())
    }

    /// Show what is playing. Buttons the playing app does not support dim.
    pub fn set_media(&mut self, media: &MediaView, tuning: &Tuning) -> Result<()> {
        let before = self.media.replace(media.clone());
        if before == *media {
            return Ok(());
        }
        self.layers.redraw_one(self.info_layer)?;
        if before.playing != media.playing {
            self.set_playing(media.playing, tuning)?;
        }
        let enabled = [media.can_previous, media.can_toggle, media.can_next];
        for (b, on) in self.buttons.iter().zip(enabled) {
            b.icon.SetOpacity(if on { 1.0 } else { 0.3 })?;
        }
        Ok(())
    }

    /// Which buttons can be used now.
    pub fn enabled(&self) -> [bool; BUTTON_COUNT] {
        let m = self.media.borrow();
        [m.can_previous, m.can_toggle, m.can_next]
    }

    /// Button rectangles (x, y, w, h) in panel-window DIPs. Only
    /// meaningful while the panel is open.
    pub fn button_rects(&self) -> [(f32, f32, f32, f32); BUTTON_COUNT] {
        BUTTON_CENTERS.map(|c| {
            (
                P::MARGIN + P::OPEN_WIDTH * 0.5 + c - BUTTON_SIZE * 0.5,
                P::TOP + BUTTON_TOP,
                BUTTON_SIZE,
                BUTTON_SIZE,
            )
        })
    }

    /// The whole drop-down arrives and leaves as one piece: a quick fade with
    /// a slight scale towards the bar. (Growing the outline from nothing cut
    /// through the content on the way in and left an empty box on the way
    /// out.)
    pub fn show(&mut self, open: bool, tuning: &Tuning) -> Result<()> {
        if self.shown == open {
            return Ok(());
        }
        self.shown = open;
        let ts = tuning.time_scale;
        let o = co(&self.pop)?;
        let g = co(&self.reveal)?;
        if tuning.reduced_motion {
            for property in ["Offset", "Size", "CornerRadius"] {
                g.StopAnimation(&crate::anim::h(property))?;
            }
            self.reveal.SetOffset(v2(0.0, 0.0))?;
            self.reveal.SetSize(self.full)?;
            self.reveal.SetCornerRadius(v2(FULL_RADIUS, FULL_RADIUS))?;
            let to = if open { 1.0 } else { 0.0 };
            return tween_scalar(&self.c, &o, "Opacity", to, Tuning::REDUCED_FADE * ts, 0.0);
        }
        let seed = (
            v2(self.origin - SEED.0 * 0.5, P::TOP),
            v2(SEED.0, SEED.1),
            v2(SEED.1 * 0.5, SEED.1 * 0.5),
        );
        if open {
            // Start from the opening under the bar item, whatever was left.
            for property in ["Offset", "Size", "CornerRadius"] {
                g.StopAnimation(&crate::anim::h(property))?;
            }
            if !self.growing {
                self.reveal.SetOffset(seed.0)?;
                self.reveal.SetSize(seed.1)?;
                self.reveal.SetCornerRadius(seed.2)?;
            }
            self.growing = true;
            // Quick on the way in, gentle on the way out, as the dock moves.
            let time = 0.24 * ts;
            tween_scalar(&self.c, &o, "Opacity", 1.0, 0.09 * ts, 0.0)?;
            tween_vec2(&self.c, &g, "Offset", v2(0.0, 0.0), time)?;
            tween_vec2(&self.c, &g, "Size", self.full, time)?;
            tween_vec2(
                &self.c,
                &g,
                "CornerRadius",
                v2(FULL_RADIUS, FULL_RADIUS),
                time,
            )
        } else {
            // Back into the bar item, fading over the last part.
            self.growing = false;
            let time = 0.24 * ts;
            tween_scalar(&self.c, &o, "Opacity", 0.0, 0.1 * ts, 0.12 * ts)?;
            tween_vec2(&self.c, &g, "Offset", seed.0, time)?;
            tween_vec2(&self.c, &g, "Size", seed.1, time)?;
            tween_vec2(&self.c, &g, "CornerRadius", seed.2, time)
        }
    }

    /// The window x (DIPs) of the bar item the drop-down grows out of.
    pub fn set_pop_origin(&mut self, x: f32) {
        self.origin = x.clamp(SEED.0 * 0.5, self.full.x - SEED.0 * 0.5);
    }

    pub fn set_button(
        &mut self,
        index: usize,
        hovered: bool,
        pressed: bool,
        tuning: &Tuning,
    ) -> Result<()> {
        let ts = tuning.time_scale;
        let Some(b) = self.buttons.get_mut(index) else {
            return Ok(());
        };
        if b.hovered != hovered {
            b.hovered = hovered;
            tween_scalar(
                &self.c,
                &co(&b.hover)?,
                "Opacity",
                if hovered { 1.0 } else { 0.0 },
                0.12 * ts,
                0.0,
            )?;
        }
        if b.pressed != pressed {
            b.pressed = pressed;
            let to = if pressed && !tuning.reduced_motion {
                0.9
            } else {
                1.0
            };
            tween_vec3(
                &self.c,
                &co(&b.holder)?,
                "Scale",
                uniform_scale(to),
                tuning.press * ts,
                0.0,
            )?;
        }
        Ok(())
    }

    /// Crossfade the play / pause icons.
    pub fn set_playing(&self, playing: bool, tuning: &Tuning) -> Result<()> {
        let d = 0.12 * tuning.time_scale;
        if let (Some(play), Some(pause)) = (&self.play_icon, &self.pause_icon) {
            tween_scalar(
                &self.c,
                &co(play)?,
                "Opacity",
                if playing { 0.0 } else { 1.0 },
                d,
                0.0,
            )?;
            tween_scalar(
                &self.c,
                &co(pause)?,
                "Opacity",
                if playing { 1.0 } else { 0.0 },
                d,
                0.0,
            )?;
        }
        Ok(())
    }

    /// Reduced motion: fade out and back while the shape steps.
    pub fn blink(&self, fade: f32) -> Result<()> {
        blink(&self.c, &self.fade, fade)
    }

    pub fn set_scale(&mut self, scale: f32) -> Result<()> {
        if (scale - self.scale).abs() < 1e-3 {
            return Ok(());
        }
        self.scale = scale;
        self.root.SetScale(uniform_scale(scale))?;
        self.layers.set_scale(scale)
    }

    /// Draw every surface again (after graphics device loss).
    pub fn redraw(&self) -> Result<()> {
        self.layers.redraw()
    }
}
