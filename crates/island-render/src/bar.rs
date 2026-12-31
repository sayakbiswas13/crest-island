//! The bar strip shown along the top of one monitor.
//!
//! ```text
//! root (scaled to the monitor DPI, monitor-wide)
//! ├─ background, bottom hairline
//! ├─ Crest mark
//! ├─ chips (press feedback, reduced-motion fade)
//! │  ├─ body: chip A and chip B as one liquid outline, so B separates from
//! │  │        A through a neck
//! │  ├─ chip A content (clipped to chip A): media icon, title, grown line
//! │  └─ chip B content (clipped to chip B): volume
//! ├─ right cluster: status icons, bell, control button, date and clock
//! └─ control center button
//! ```
//!
//! Every position that depends on a chip is an expression bound to the shared
//! [`Motion`], so once a spring starts, the bar moves in the system compositor
//! without this process doing anything per frame.

use std::cell::RefCell;
use std::rc::Rc;

use island_core::layout::bar as B;
use island_core::{control_button_left, Tuning, View};
use windows::core::{Interface, Result};
use windows::UI::Composition::{
    CompositionRoundedRectangleGeometry, Compositor, ContainerVisual, SpriteVisual, Visual,
};

use crate::anim::{tween_scalar, tween_vec2, tween_vec3, uniform_scale};
use crate::content::{glyph, MediaView, Toggle};
use crate::gfx::{Gfx, TextStyle};
use crate::motion::Motion;
use crate::surface::{blink, co, color, liquid, v2, v3, Group, Layers};
use crate::theme::Theme;

/// Blur radius (standard deviation, DIPs) of the liquid outline. Larger makes
/// a longer, softer neck but rounds the chip ends more.
const LIQUID_SIGMA: f32 = 3.0;
/// The liquid region starts this far left of chip A (room for the blur).
const LIQUID_PAD: f32 = 16.0;
const LIQUID_WIDTH: f32 = 420.0;
const PRESS_SCALE: f32 = 0.96;
const RIGHT_WIDTH: f32 = 280.0;

/// Room for the title in the resting chip and for the line in the grown one.
const TITLE_WIDTH: f32 = 158.0;
const LINE_WIDTH: f32 = 242.0;

type Plate = (
    windows::UI::Composition::ShapeVisual,
    windows::UI::Composition::CompositionRoundedRectangleGeometry,
);

/// Cross-fade of the status icons when one changes, seconds.
/// The highlight under a bar item glides to the next item in this time:
/// the same as the highlight inside the drop-downs.
const PLATE_GLIDE: f32 = 0.12;
const STATUS_FADE: f32 = 0.18;

/// A status icon at the right of the bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatusItem {
    Battery,
    Volume,
    Wifi,
    Bluetooth,
    /// Programs running in the background.
    Apps,
}

/// Text and status the drawn layers read when they paint.
#[derive(Default)]
struct BarState {
    title: String,
    line: String,
    playing: bool,
    /// Chip A belongs to the timer: its mark is the timer's.
    timer: bool,
    volume: String,
    muted: bool,
    /// (radio, connected to a network / a device).
    wifi: (Toggle, bool),
    bluetooth: (Toggle, bool),
    /// How many notifications; `None` hides the bell (no access).
    notices: Option<usize>,
    /// (percent, charging, on mains power); `None` without a battery.
    battery: Option<(Option<u8>, bool, bool)>,
    clock: String,
    /// Where each status icon was last drawn: (item, left, right) in the
    /// right-hand layer's own DIPs.
    zones: Vec<(StatusItem, f32, f32)>,
}

#[derive(Clone, Copy)]
enum Chip {
    A,
    B,
}

pub struct BarScene {
    c: Compositor,
    motion: Rc<Motion>,
    theme: Theme,
    scale: f32,
    root: ContainerVisual,
    background: SpriteVisual,
    hairline: SpriteVisual,
    chips: ContainerVisual,
    body_slot: ContainerVisual,
    right: ContainerVisual,
    clock: ContainerVisual,
    clock_layer: usize,
    layers: Layers,
    icon: Group,
    compact: Group,
    second: Group,
    peek: Group,
    state: Rc<RefCell<BarState>>,
    icon_layer: usize,
    title_layer: usize,
    line_layer: usize,
    volume_layers: (usize, usize),
    right_layer: usize,
    control: ContainerVisual,
    /// Plates behind bar items, made on first use: [0] the item whose
    /// drop-down is open, [1] the item under the pointer.
    plates: [Option<Plate>; 2],
    plate_zones: [Option<(f32, f32)>; 2],
    control_hover: Option<SpriteVisual>,
    control_open: Option<SpriteVisual>,
    control_state: (bool, bool, bool),
    liquid: bool,
    notes: Vec<String>,
}

impl BarScene {
    /// `width` is the monitor width in DIPs at `scale`.
    pub fn new(
        gfx: &Rc<Gfx>,
        motion: &Rc<Motion>,
        width: f32,
        scale: f32,
        view: View,
        clock: &str,
    ) -> Result<Self> {
        let c = motion.compositor().clone();
        let t = Theme::DARK;
        let root = c.CreateContainerVisual()?;
        root.SetScale(uniform_scale(scale))?;

        let background = c.CreateSpriteVisual()?;
        crate::glass::dress(&c, &background)?;
        root.Children()?.InsertAtTop(&background)?;
        let hairline = c.CreateSpriteVisual()?;
        // Glass has no outline (as on the dock); the solid bar keeps its line.
        let line = if crate::glass::enabled() { 0.0 } else { 0.7 };
        hairline.SetBrush(&c.CreateColorBrushWithColor(color(t.edge.with_alpha(line)))?)?;
        root.Children()?.InsertAtTop(&hairline)?;

        let mut layers = Layers::new(gfx, &c, scale);

        // Crest mark: two stacked chevrons, the upper one in the accent.
        layers.add(
            &root,
            B::PADDING,
            (B::HEIGHT - B::MARK_SIZE) * 0.5,
            B::MARK_SIZE,
            B::MARK_SIZE,
            move |p| {
                for (dy, col) in [(4.5f32, t.text_dim.with_alpha(0.75)), (0.0, t.accent)] {
                    p.fill_polygon(
                        &[
                            (1.5, 8.5 + dy),
                            (8.0, 2.0 + dy),
                            (14.5, 8.5 + dy),
                            (12.7, 10.3 + dy),
                            (8.0, 5.6 + dy),
                            (3.3, 10.3 + dy),
                        ],
                        col,
                    )?;
                }
                Ok(())
            },
        )?;

        let chips = c.CreateContainerVisual()?;
        root.Children()?.InsertAtTop(&chips)?;
        // Press feedback scales around the middle of chip A.
        motion.bind(
            &chips,
            "CenterPoint",
            &format!(
                "Vector3({} + m.AW * 0.5, {}, 0)",
                B::CHIP_LEFT,
                B::HEIGHT * 0.5
            ),
        )?;
        let body_slot = c.CreateContainerVisual()?;
        chips.Children()?.InsertAtTop(&body_slot)?;

        let mid = B::HEIGHT * 0.5;
        let clip_a = c.CreateContainerVisual()?;
        clip_a.SetSize(v2(B::CHIP_LEFT + LIQUID_WIDTH, B::HEIGHT))?;
        chips.Children()?.InsertAtTop(&clip_a)?;
        let clip_b = c.CreateContainerVisual()?;
        clip_b.SetSize(v2(B::CHIP_LEFT + LIQUID_WIDTH, B::HEIGHT))?;
        chips.Children()?.InsertAtTop(&clip_b)?;

        let icon = Group::new(&c, &clip_a, (B::CHIP_LEFT + 14.0, mid), view.chip)?;
        let compact = Group::new(
            &c,
            &clip_a,
            (B::CHIP_LEFT + 98.0, mid),
            view.chip && !view.peek,
        )?;
        let peek = Group::new(
            &c,
            &clip_a,
            (B::CHIP_LEFT + 140.0, mid),
            view.chip && view.peek,
        )?;
        let second = Group::new(&c, &clip_b, (B::CHIP_LEFT + 246.0, mid), view.second)?;
        let control = c.CreateContainerVisual()?;
        control.SetSize(v2(B::CONTROL_WIDTH, B::CHIP_HEIGHT))?;
        control.SetCenterPoint(v3(B::CONTROL_WIDTH * 0.5, B::CHIP_HEIGHT * 0.5))?;
        root.Children()?.InsertAtTop(&control)?;

        let right = c.CreateContainerVisual()?;
        root.Children()?.InsertAtTop(&right)?;
        let clock_holder = c.CreateContainerVisual()?;
        root.Children()?.InsertAtTop(&clock_holder)?;

        let mut scene = Self {
            c,
            motion: motion.clone(),
            theme: t,
            scale,
            root,
            background,
            hairline,
            chips,
            body_slot,
            right,
            clock: clock_holder,
            clock_layer: 0,
            layers,
            icon,
            compact,
            second,
            peek,
            state: Rc::new(RefCell::new(BarState {
                clock: clock.to_owned(),
                ..BarState::default()
            })),
            icon_layer: 0,
            title_layer: 0,
            line_layer: 0,
            volume_layers: (0, 0),
            right_layer: 0,
            control,
            plates: [None, None],
            plate_zones: [None, None],
            control_hover: None,
            control_open: None,
            control_state: (false, false, view.panel == island_core::Panel::Control),
            liquid: false,
            notes: Vec::new(),
        };
        clip_a.SetClip(
            &scene
                .c
                .CreateGeometricClipWithGeometry(&scene.chip_geometry(Chip::A, B::CHIP_LEFT)?)?,
        )?;
        clip_b.SetClip(
            &scene
                .c
                .CreateGeometricClipWithGeometry(&scene.chip_geometry(Chip::B, B::CHIP_LEFT)?)?,
        )?;
        scene.build_body()?;
        scene.build_content()?;
        scene.set_width(width)?;
        Ok(scene)
    }

    pub fn root(&self) -> Result<Visual> {
        self.root.cast()
    }

    /// Things that degraded at start-up (for the lab and the log).
    pub fn notes(&self) -> &[String] {
        &self.notes
    }

    pub fn is_liquid(&self) -> bool {
        self.liquid
    }

    /// A rounded rectangle that follows one chip. `left` is where chip A's
    /// left edge sits in the coordinate space the geometry is used in.
    fn chip_geometry(&self, chip: Chip, left: f32) -> Result<CompositionRoundedRectangleGeometry> {
        let g = self.c.CreateRoundedRectangleGeometry()?;
        let (top, h, r) = (B::CHIP_TOP, B::CHIP_HEIGHT, B::CHIP_RADIUS);
        let width = match chip {
            Chip::A => "Max(m.AW, 0)",
            Chip::B => "Max(m.BW, 0)",
        };
        self.motion
            .bind(&g, "Size", &format!("Vector2({width}, {h})"))?;
        self.motion.bind(
            &g,
            "CornerRadius",
            &format!("Vector2(Min({r}, {width} * 0.5), {r})"),
        )?;
        match chip {
            Chip::A => g.SetOffset(v2(left, top))?,
            Chip::B => self
                .motion
                .bind(&g, "Offset", &format!("Vector2({left} + m.BO, {top})"))?,
        }
        Ok(g)
    }

    /// Build the chip outline. Tries the liquid pipeline first; if the effect
    /// cannot be created on this system, falls back to plain shapes so a chip
    /// is never empty.
    fn build_body(&mut self) -> Result<()> {
        self.body_slot.Children()?.RemoveAll()?;
        let shapes = self.c.CreateShapeVisual()?;
        shapes.SetSize(v2(LIQUID_WIDTH, B::HEIGHT))?;
        let fill = self.c.CreateColorBrushWithColor(color(self.theme.chip))?;
        for chip in [Chip::A, Chip::B] {
            let shape = self
                .c
                .CreateSpriteShapeWithGeometry(&self.chip_geometry(chip, LIQUID_PAD)?)?;
            shape.SetFillBrush(&fill)?;
            shapes.Shapes()?.Append(&shape)?;
        }
        let made = liquid(
            &self.c,
            &shapes.cast()?,
            LIQUID_WIDTH,
            B::HEIGHT,
            self.scale,
            LIQUID_SIGMA,
            self.theme.edge,
            self.theme.chip,
        );
        let body: Visual = match made {
            Ok(body) => {
                self.liquid = true;
                body
            }
            Err(e) => {
                self.liquid = false;
                self.notes.push(format!(
                    "liquid outline unavailable ({e}); using plain shapes"
                ));
                shapes.SetScale(uniform_scale(1.0))?;
                shapes.cast()?
            }
        };
        body.SetOffset(v3(B::CHIP_LEFT - LIQUID_PAD, 0.0))?;
        self.body_slot.Children()?.InsertAtTop(&body)?;
        Ok(())
    }

    /// A container whose offset follows a chip.
    fn anchor(&self, parent: &ContainerVisual, expression: &str) -> Result<ContainerVisual> {
        let a = self.c.CreateContainerVisual()?;
        self.motion.bind(&a, "Offset", expression)?;
        parent.Children()?.InsertAtTop(&a)?;
        Ok(a)
    }

    fn build_content(&mut self) -> Result<()> {
        let t = self.theme;
        let (left, top, ch) = (B::CHIP_LEFT, B::CHIP_TOP, B::CHIP_HEIGHT);
        let label = TextStyle {
            size: 12.0,
            weight: 500,
            tabular: false,
        };
        let digits = TextStyle {
            size: 12.0,
            weight: 600,
            tabular: true,
        };
        let (_, label_h) = self.layers.gfx().measure("Ag", label, f32::INFINITY)?;
        let text_y = (ch - label_h) * 0.5;

        // --- chip A: a small tile that shows whether media is playing, then
        // its title; grown, the title and artist.
        let state = self.state.clone();
        let icon = self.icon.visual.clone();
        self.icon_layer = self
            .layers
            .add(&icon, left + 6.0, top + 4.0, 16.0, 16.0, move |p| {
                if state.borrow().timer {
                    return p.icon(glyph::TIMER, 8.0, 8.0, 16.0, t.accent);
                }
                p.fill_round_rect(0.0, 0.0, 16.0, 16.0, 5.0, t.accent);
                if state.borrow().playing {
                    for (i, bar) in [5.0f32, 9.0, 6.0].into_iter().enumerate() {
                        p.fill_round_rect(
                            4.0 + i as f32 * 3.5,
                            8.0 - bar * 0.5,
                            1.5,
                            bar,
                            0.75,
                            t.surface,
                        );
                    }
                } else {
                    p.fill_round_rect(5.0, 4.5, 2.0, 7.0, 1.0, t.surface);
                    p.fill_round_rect(9.0, 4.5, 2.0, 7.0, 1.0, t.surface);
                }
                Ok(())
            })?;
        let state = self.state.clone();
        let compact = self.compact.visual.clone();
        self.title_layer =
            self.layers
                .add(&compact, left + 28.0, top, TITLE_WIDTH, ch, move |p| {
                    p.text(
                        &state.borrow().title,
                        0.0,
                        text_y,
                        label,
                        TITLE_WIDTH,
                        t.text,
                    )
                })?;
        let state = self.state.clone();
        let peek = self.peek.visual.clone();
        self.line_layer = self
            .layers
            .add(&peek, left + 28.0, top, LINE_WIDTH, ch, move |p| {
                p.text(&state.borrow().line, 0.0, text_y, label, LINE_WIDTH, t.text)
            })?;

        // --- chip B: output volume, shown briefly when it changes.
        let second = self.second.visual.clone();
        let b = self.anchor(&second, &format!("Vector3({left} + m.BO, {top}, 0)"))?;
        let state = self.state.clone();
        let glyph_layer = self.layers.add(&b, 6.0, 4.0, 16.0, 16.0, move |p| {
            let muted = state.borrow().muted;
            p.icon(
                if muted { glyph::MUTE } else { glyph::VOLUME },
                8.0,
                8.0,
                14.0,
                if muted { t.text_dim } else { t.accent },
            )
        })?;
        let state = self.state.clone();
        let value_layer = self.layers.add(&b, 28.0, 0.0, 48.0, ch, move |p| {
            p.text(&state.borrow().volume, 0.0, text_y, digits, 48.0, t.text)
        })?;
        self.volume_layers = (glyph_layer, value_layer);

        // --- right end, from the edge inwards: date and time, the control
        // center button, the bell, then status icons for what is there.
        let time = TextStyle {
            size: 12.5,
            weight: 500,
            tabular: true,
        };
        let small = TextStyle {
            size: 11.5,
            weight: 500,
            tabular: true,
        };
        let state = self.state.clone();
        let clock = self.clock.clone();
        self.clock_layer =
            self.layers
                .add(&clock, 0.0, 0.0, B::CLOCK_WIDTH, B::HEIGHT, move |p| {
                    let s = state.borrow();
                    let (tw, th) = p.measure(&s.clock, time)?;
                    p.text(
                        &s.clock,
                        B::CLOCK_WIDTH - tw,
                        (B::HEIGHT - th) * 0.5,
                        time,
                        f32::INFINITY,
                        t.text,
                    )
                })?;
        let state = self.state.clone();
        let right = self.right.clone();
        self.right_layer = self
            .layers
            .add(&right, 0.0, 0.0, RIGHT_WIDTH, B::HEIGHT, move |p| {
                let mut zones = Vec::new();
                let s = state.borrow();
                let cy = B::HEIGHT * 0.5;
                // The bell has a fixed place (it is clickable).
                if let Some(count) = s.notices {
                    let x = RIGHT_WIDTH - B::BELL_WIDTH;
                    let ink = if count > 0 { t.text } else { t.text_dim };
                    p.icon(glyph::BELL, x + 12.0, cy, 14.0, ink)?;
                    if count > 0 {
                        let text = if count > 99 {
                            "99+".to_owned()
                        } else {
                            count.to_string()
                        };
                        let (_, th) = p.measure(&text, small)?;
                        p.text(&text, x + 22.0, (B::HEIGHT - th) * 0.5, small, 20.0, t.text)?;
                    }
                }
                // Everything else packs leftwards from the bell.
                let mut x = RIGHT_WIDTH - B::BELL_WIDTH - 10.0;
                if let Some((percent, charging, plugged)) = s.battery {
                    let right_edge = x + 5.0;
                    let ink = if charging { t.accent } else { t.text };
                    if let Some(pc) = percent {
                        let text = format!("{pc}%");
                        let (pw, ph) = p.measure(&text, small)?;
                        x -= pw;
                        p.text(
                            &text,
                            x,
                            (B::HEIGHT - ph) * 0.5,
                            small,
                            f32::INFINITY,
                            t.text_dim,
                        )?;
                        x -= 6.0;
                    }
                    x = x.floor() - 22.0;
                    p.stroke_round_rect(x + 0.5, 10.5, 18.0, 10.0, 3.0, 1.0, ink.with_alpha(0.7));
                    p.fill_round_rect(x + 19.5, 13.5, 2.0, 4.0, 1.0, ink.with_alpha(0.7));
                    if let Some(pc) = percent {
                        let w = (14.0 * f32::from(pc.min(100)) / 100.0).max(1.5);
                        p.fill_round_rect(x + 2.5, 12.5, w, 6.0, 1.5, ink);
                    }
                    // On mains power: a bolt beside the battery (in the accent
                    // colour while it is charging).
                    if plugged {
                        x -= 8.0;
                        use crate::gfx::Seg::{Close, Line, Move};
                        p.path(
                            &[
                                Move(x + 4.6, 10.0),
                                Line(x + 0.6, 16.4),
                                Line(x + 3.2, 16.4),
                                Line(x + 2.2, 22.0),
                                Line(x + 6.4, 15.0),
                                Line(x + 3.8, 15.0),
                                Close,
                            ],
                            true,
                            0.6,
                            ink,
                        )?;
                    }
                    zones.push((StatusItem::Battery, x - 6.0, right_edge));
                    x -= 14.0;
                }
                let mut icon = |item: StatusItem, glyph: char, ink| -> Result<()> {
                    x -= 10.0;
                    p.icon(glyph, x, cy, 15.0, ink)?;
                    zones.push((item, x - 14.0, x + 14.0));
                    x -= 18.0;
                    Ok(())
                };
                if !s.volume.is_empty() {
                    if s.muted {
                        icon(StatusItem::Volume, glyph::MUTE, t.text_dim)?;
                    } else {
                        icon(StatusItem::Volume, glyph::VOLUME, t.text)?;
                    }
                }
                // A radio that is off is shown dimmed; one that does not
                // exist is not shown.
                let shade = |(radio, linked): (Toggle, bool)| match (radio, linked) {
                    (Toggle::On, true) => Some(t.text),
                    (Toggle::On, false) => Some(t.text.with_alpha(0.6)),
                    (Toggle::Off, _) => Some(t.text.with_alpha(0.28)),
                    (Toggle::Unavailable, _) => None,
                };
                if let Some(ink) = shade(s.wifi) {
                    icon(StatusItem::Wifi, glyph::WIFI, ink)?;
                }
                if let Some(ink) = shade(s.bluetooth) {
                    icon(StatusItem::Bluetooth, glyph::BLUETOOTH, ink)?;
                }
                // Programs running in the background: always there.
                icon(StatusItem::Apps, glyph::APPS, t.text.with_alpha(0.8))?;
                drop(s);
                state.borrow_mut().zones = zones;
                Ok(())
            })?;

        // --- control center button: two sliders.
        let (bw, bh) = (B::CONTROL_WIDTH, ch);
        let control = self.control.clone();
        let plate = |layers: &mut Layers, alpha: f32| -> Result<SpriteVisual> {
            let i = layers.add(&control, 0.0, 0.0, bw, bh, move |p| {
                p.fill_round_rect(0.0, 0.0, bw, bh, 8.0, t.text.with_alpha(alpha));
                Ok(())
            })?;
            Ok(layers.visual(i).clone())
        };
        let hover = plate(&mut self.layers, 0.10)?;
        hover.SetOpacity(0.0)?;
        let open = plate(&mut self.layers, 0.16)?;
        open.SetOpacity(0.0)?;
        self.control_hover = Some(hover);
        self.control_open = Some(open);
        self.layers.add(&control, 0.0, 0.0, bw, bh, move |p| {
            let cx = bw * 0.5;
            for (y, knob) in [(8.5f32, 4.0f32), (15.5, -4.0)] {
                p.fill_round_rect(cx - 8.0, y - 0.75, 16.0, 1.5, 0.75, t.text_dim);
                p.fill_circle(cx + knob, y, 3.0, t.surface);
                p.fill_circle(cx + knob, y, 2.25, t.text);
            }
            Ok(())
        })?;
        Ok(())
    }

    /// Where a status icon is on a bar `width` wide: (left, right) in DIPs.
    pub fn status_zone(&self, width: f32, item: StatusItem) -> Option<(f32, f32)> {
        let origin = control_button_left(width) - B::ITEM_GAP - RIGHT_WIDTH;
        self.state
            .borrow()
            .zones
            .iter()
            .find(|z| z.0 == item)
            .map(|z| (origin + z.1, origin + z.2))
    }

    /// Light the bar item between `zone` (left, right), or none: the one
    /// whose drop-down is open.
    pub fn set_active(&mut self, zone: Option<(f32, f32)>, tuning: &Tuning) -> Result<()> {
        self.set_plate(0, zone, tuning)
    }

    /// Likewise, more faintly, the item under the pointer.
    pub fn set_hover_item(&mut self, zone: Option<(f32, f32)>, tuning: &Tuning) -> Result<()> {
        self.set_plate(1, zone, tuning)
    }

    /// The zone of the control center button on a bar `width` wide.
    pub fn control_zone(width: f32) -> (f32, f32) {
        let left = control_button_left(width);
        (left, left + B::CONTROL_WIDTH)
    }

    fn set_plate(&mut self, slot: usize, zone: Option<(f32, f32)>, tuning: &Tuning) -> Result<()> {
        let before = self.plate_zones[slot];
        if before == zone {
            return Ok(());
        }
        self.plate_zones[slot] = zone;
        if self.plates[slot].is_none() {
            let t = Theme::DARK;
            let visual = self.c.CreateShapeVisual()?;
            visual.SetSize(v2(8000.0, B::HEIGHT))?;
            visual.SetOpacity(0.0)?;
            let geometry = self.c.CreateRoundedRectangleGeometry()?;
            geometry.SetCornerRadius(v2(8.0, 8.0))?;
            let plate = self.c.CreateSpriteShapeWithGeometry(&geometry)?;
            let alpha = if slot == 0 { 0.16 } else { 0.09 };
            plate.SetFillBrush(
                &self
                    .c
                    .CreateColorBrushWithColor(color(t.text.with_alpha(alpha)))?,
            )?;
            visual.Shapes()?.Append(&plate)?;
            self.root
                .Children()?
                .InsertAbove(&visual, &self.background)?;
            self.plates[slot] = Some((visual, geometry));
        }
        let Some((visual, geometry)) = &self.plates[slot] else {
            return Ok(());
        };
        let time = if tuning.reduced_motion { 0.0 } else { 0.12 } * tuning.time_scale;
        let Some((left, right)) = zone else {
            return tween_scalar(&self.c, &co(visual)?, "Opacity", 0.0, time, 0.0);
        };
        let (offset, size) = (
            v2(left, B::CHIP_TOP),
            v2(right - left, B::HEIGHT - B::CHIP_TOP * 2.0),
        );
        if before.is_some() && !tuning.reduced_motion {
            // Already lit: glide from the last item to this one.
            let glide = PLATE_GLIDE * tuning.time_scale;
            tween_vec2(&self.c, &co(geometry)?, "Offset", offset, glide)?;
            tween_vec2(&self.c, &co(geometry)?, "Size", size, glide)?;
        } else {
            let g = co(geometry)?;
            g.StopAnimation(&windows::core::HSTRING::from("Offset"))?;
            g.StopAnimation(&windows::core::HSTRING::from("Size"))?;
            geometry.SetOffset(offset)?;
            geometry.SetSize(size)?;
        }
        tween_scalar(&self.c, &co(visual)?, "Opacity", 1.0, time, 0.0)
    }

    /// The status icon at bar x `px` (DIPs) on a bar `width` wide, if any.
    pub fn status_item_at(&self, width: f32, px: f32) -> Option<StatusItem> {
        let local = px - (control_button_left(width) - B::ITEM_GAP - RIGHT_WIDTH);
        let state = self.state.borrow();
        let zones = &state.zones;
        let lo = zones.iter().map(|z| z.1).fold(f32::MAX, f32::min);
        // The row of icons runs up to the bell, with no dead strip between:
        // a point in a gap belongs to the icon whose edge is nearest, so the
        // highlight glides from icon to icon and on to the bell without
        // dropping out on the way.
        let hi = RIGHT_WIDTH - B::BELL_WIDTH;
        if zones.is_empty() || !(lo..hi).contains(&local) {
            return None;
        }
        let gap = |z: &(StatusItem, f32, f32)| (z.1 - local).max(local - z.2).max(0.0);
        zones
            .iter()
            .min_by(|a, b| gap(a).total_cmp(&gap(b)))
            .map(|z| z.0)
    }

    /// Monitor width changed (resolution or scale).
    pub fn set_width(&mut self, width: f32) -> Result<()> {
        let px = 1.0 / self.scale;
        self.root.SetSize(v2(width, B::HEIGHT))?;
        self.background.SetSize(v2(width, B::HEIGHT))?;
        self.hairline.SetSize(v2(width, px))?;
        self.hairline.SetOffset(v3(0.0, B::HEIGHT - px))?;
        let button = control_button_left(width);
        self.control.SetOffset(v3(button, B::CHIP_TOP))?;
        self.right
            .SetOffset(v3(button - B::ITEM_GAP - RIGHT_WIDTH, 0.0))?;
        self.clock
            .SetOffset(v3(width - B::EDGE_PAD - B::CLOCK_WIDTH, 0.0))?;
        Ok(())
    }

    /// Monitor scale changed: rebuild the outline and redraw text at the new
    /// size. `width` is the monitor width in DIPs at the new scale.
    pub fn set_scale(&mut self, scale: f32, width: f32) -> Result<()> {
        if (scale - self.scale).abs() > 1e-3 {
            self.scale = scale;
            self.root.SetScale(uniform_scale(scale))?;
            self.build_body()?;
            self.layers.set_scale(scale)?;
        }
        self.set_width(width)
    }

    /// Bring in the content for `view`; it follows the shape.
    pub fn show(&mut self, view: View, tuning: &Tuning) -> Result<()> {
        self.icon.show(&self.c, view.chip, tuning)?;
        self.compact
            .show(&self.c, view.chip && !view.peek, tuning)?;
        self.peek.show(&self.c, view.chip && view.peek, tuning)?;
        self.second.show(&self.c, view.second, tuning)
    }

    /// What is playing. With `None` the last text stays, so it can fade out
    /// with its chip.
    pub fn set_media(&self, media: Option<&MediaView>) -> Result<()> {
        let Some(m) = media else { return Ok(()) };
        let (title, line) = (m.short().to_owned(), m.line());
        let mut s = self.state.borrow_mut();
        let text_changed = s.title != title || s.line != line;
        let icon_changed = s.playing != m.playing;
        s.title = title;
        s.line = line;
        s.playing = m.playing;
        drop(s);
        if text_changed {
            self.layers.redraw_one(self.title_layer)?;
            self.layers.redraw_one(self.line_layer)?;
        }
        if icon_changed {
            self.layers.redraw_one(self.icon_layer)?;
        }
        Ok(())
    }

    /// Chip A as the timer's chip: the time, and the line it shows when it
    /// grows for a moment.
    pub fn set_chip(&self, text: &str, line: &str) -> Result<()> {
        let mut s = self.state.borrow_mut();
        let (text_changed, mark_changed) = (s.title != text || s.line != line, !s.timer);
        s.title = text.to_owned();
        s.line = line.to_owned();
        s.timer = true;
        drop(s);
        if text_changed {
            self.layers.redraw_one(self.title_layer)?;
            self.layers.redraw_one(self.line_layer)?;
        }
        if mark_changed {
            self.layers.redraw_one(self.icon_layer)?;
        }
        Ok(())
    }

    /// Output volume (0..=1) for the volume chip.
    pub fn set_volume(&mut self, level: f32, muted: bool) -> Result<()> {
        let text = if muted {
            "Muted".to_owned()
        } else {
            format!("{}%", (level.clamp(0.0, 1.0) * 100.0).round() as u32)
        };
        let mut s = self.state.borrow_mut();
        if s.volume == text && s.muted == muted {
            return Ok(());
        }
        let mute_changed = s.muted != muted;
        s.volume = text;
        s.muted = muted;
        drop(s);
        self.layers.redraw_one(self.volume_layers.0)?;
        self.layers.redraw_one(self.volume_layers.1)?;
        // A level on the move is drawn at once; mute fades over.
        if mute_changed {
            self.layers.redraw_fade(self.right_layer, STATUS_FADE)
        } else {
            self.layers.redraw_one(self.right_layer)
        }
    }

    /// Wi-Fi and Bluetooth: the radio, and whether it is connected to a
    /// network / a device.
    pub fn set_radios(&mut self, wifi: (Toggle, bool), bluetooth: (Toggle, bool)) -> Result<()> {
        let mut s = self.state.borrow_mut();
        if s.wifi == wifi && s.bluetooth == bluetooth {
            return Ok(());
        }
        s.wifi = wifi;
        s.bluetooth = bluetooth;
        drop(s);
        self.layers.redraw_fade(self.right_layer, STATUS_FADE)
    }

    /// Notification count on the bell; `None` hides the bell.
    pub fn set_notices(&mut self, count: Option<usize>) -> Result<()> {
        if self.state.borrow().notices == count {
            return Ok(());
        }
        self.state.borrow_mut().notices = count;
        self.layers.redraw_fade(self.right_layer, STATUS_FADE)
    }

    /// Battery (percent, charging, on mains power); `None` hides it.
    pub fn set_battery(&mut self, battery: Option<(Option<u8>, bool, bool)>) -> Result<()> {
        if self.state.borrow().battery == battery {
            return Ok(());
        }
        self.state.borrow_mut().battery = battery;
        self.layers.redraw_fade(self.right_layer, STATUS_FADE)
    }

    /// Hover, press and open feedback on the control center button.
    pub fn set_control_button(
        &mut self,
        hovered: bool,
        pressed: bool,
        open: bool,
        tuning: &Tuning,
    ) -> Result<()> {
        let ts = tuning.time_scale;
        let (was_hovered, was_pressed, was_open) = self.control_state;
        self.control_state = (hovered, pressed, open);
        // Hover and "open" are shown by the same gliding plates as every
        // other bar item (`set_hover_item`, `set_active`), so the button has
        // no highlight of its own: only its press.
        let _ = (was_hovered, was_open);
        if pressed != was_pressed && !tuning.reduced_motion {
            let to = if pressed { 0.9 } else { 1.0 };
            tween_vec3(
                &self.c,
                &co(&self.control)?,
                "Scale",
                uniform_scale(to),
                tuning.press * ts,
                0.0,
            )?;
        }
        Ok(())
    }

    /// Press feedback on the chips.
    pub fn press(&self, down: bool, tuning: &Tuning) -> Result<()> {
        if tuning.reduced_motion {
            return Ok(());
        }
        let ts = tuning.time_scale;
        let (to, duration) = if down {
            (PRESS_SCALE, tuning.press)
        } else {
            (1.0, tuning.press * 2.0)
        };
        tween_vec3(
            &self.c,
            &co(&self.chips)?,
            "Scale",
            uniform_scale(to),
            duration * ts,
            0.0,
        )
    }

    /// Reduced motion: fade the chips out and back while the shape steps.
    pub fn blink(&self, fade: f32) -> Result<()> {
        blink(&self.c, &self.chips, fade)
    }

    /// Show a new date and time. Draws only if the text changed.
    pub fn set_clock(&self, text: &str) -> Result<()> {
        if self.state.borrow().clock == text {
            return Ok(());
        }
        self.state.borrow_mut().clock = text.to_owned();
        self.layers.redraw_one(self.clock_layer)
    }

    /// Draw every surface again (after graphics device loss).
    pub fn redraw(&self) -> Result<()> {
        self.layers.redraw()
    }

    pub fn layer_count(&self) -> usize {
        self.layers.len()
    }
}
