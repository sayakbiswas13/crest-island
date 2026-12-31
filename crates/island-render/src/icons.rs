//! The app's own icon set: line icons on a 20-unit grid, one stroke weight,
//! round caps and joins. Drawn as geometry, so they stay crisp at any size
//! and do not depend on an icon font being installed.

use windows::core::Result;

use crate::content::glyph;
use crate::gfx::{Painter, Seg};
use crate::theme::Rgba;

use Seg::{Arc, Close, Line, Move, Quad};

/// Stroke weight in grid units.
const WEIGHT: f32 = 1.6;

struct Pen<'a, 'b> {
    p: &'a Painter<'b>,
    /// Where grid (0, 0) lands, and the size of one grid unit.
    ox: f32,
    oy: f32,
    s: f32,
    c: Rgba,
}

impl Pen<'_, '_> {
    fn map(&self, seg: Seg) -> Seg {
        let (x, y) = (|v: f32| self.ox + v * self.s, |v: f32| self.oy + v * self.s);
        match seg {
            Move(a, b) => Move(x(a), y(b)),
            Line(a, b) => Line(x(a), y(b)),
            Quad(a, b, c, d) => Quad(x(a), y(b), x(c), y(d)),
            Arc(r, a, b, cw) => Arc(r * self.s, x(a), y(b), cw),
            Close => Close,
        }
    }

    fn path(&self, segs: &[Seg], fill: bool) -> Result<()> {
        let mapped: Vec<Seg> = segs.iter().map(|s| self.map(*s)).collect();
        // Never thinner than a clear line on screen.
        let width = (WEIGHT * self.s).max(1.25);
        self.p.path(&mapped, fill, width, self.c)
    }

    fn line(&self, segs: &[Seg]) -> Result<()> {
        self.path(segs, false)
    }

    /// Filled, with the outline too so corners are as round as the lines.
    fn solid(&self, segs: &[Seg]) -> Result<()> {
        self.path(segs, true)
    }

    fn dot(&self, x: f32, y: f32, r: f32) {
        self.p.fill_circle(
            self.ox + x * self.s,
            self.oy + y * self.s,
            r * self.s,
            self.c,
        );
    }

    fn ring(&self, x: f32, y: f32, r: f32) {
        let width = (WEIGHT * self.s).max(1.25);
        self.p.stroke_circle(
            self.ox + x * self.s,
            self.oy + y * self.s,
            r * self.s,
            width,
            self.c,
        );
    }

    fn frame(&self, x: f32, y: f32, w: f32, h: f32, r: f32) {
        let width = (WEIGHT * self.s).max(1.25);
        self.p.stroke_round_rect(
            self.ox + x * self.s,
            self.oy + y * self.s,
            w * self.s,
            h * self.s,
            r * self.s,
            width,
            self.c,
        );
    }

    fn block(&self, x: f32, y: f32, w: f32, h: f32, r: f32) {
        self.p.fill_round_rect(
            self.ox + x * self.s,
            self.oy + y * self.s,
            w * self.s,
            h * self.s,
            r * self.s,
            self.c,
        );
    }

    fn speaker(&self) -> Result<()> {
        self.solid(&[
            Move(3.2, 8.1),
            Line(6.0, 8.1),
            Line(9.8, 4.8),
            Line(9.8, 15.2),
            Line(6.0, 11.9),
            Line(3.2, 11.9),
            Close,
        ])
    }
}

/// Draw the icon for `id` (one of [`glyph`]'s) centred on (cx, cy), about
/// `size` DIPs across. `false` when this set has no drawing for it.
pub fn draw(p: &Painter, id: char, cx: f32, cy: f32, size: f32, c: Rgba) -> Result<bool> {
    let s = size / 15.0;
    let pen = Pen {
        p,
        ox: cx - 10.0 * s,
        oy: cy - 10.0 * s,
        s,
        c,
    };
    match id {
        glyph::WIFI => {
            // Three arcs fanning up from a dot.
            for r in [4.2_f32, 7.7, 11.2] {
                let d = r * std::f32::consts::FRAC_1_SQRT_2;
                pen.line(&[Move(10.0 - d, 16.0 - d), Arc(r, 10.0 + d, 16.0 - d, true)])?;
            }
            pen.dot(10.0, 15.6, 1.3);
        }
        glyph::BLUETOOTH => pen.line(&[
            Move(6.2, 6.6),
            Line(13.8, 13.4),
            Line(10.0, 17.0),
            Line(10.0, 3.0),
            Line(13.8, 6.6),
            Line(6.2, 13.4),
        ])?,
        glyph::VOLUME => {
            pen.speaker()?;
            pen.line(&[Move(12.6, 7.6), Quad(14.6, 10.0, 12.6, 12.4)])?;
            pen.line(&[Move(15.0, 5.4), Quad(18.6, 10.0, 15.0, 14.6)])?;
        }
        glyph::MUTE => {
            pen.speaker()?;
            pen.line(&[Move(13.4, 7.9), Line(17.6, 12.1)])?;
            pen.line(&[Move(17.6, 7.9), Line(13.4, 12.1)])?;
        }
        glyph::BRIGHTNESS => {
            pen.ring(10.0, 10.0, 3.3);
            for i in 0..8 {
                let a = i as f32 * std::f32::consts::FRAC_PI_4;
                let (sin, cos) = a.sin_cos();
                pen.line(&[
                    Move(10.0 + cos * 6.1, 10.0 + sin * 6.1),
                    Line(10.0 + cos * 7.9, 10.0 + sin * 7.9),
                ])?;
            }
        }
        glyph::PLAY => pen.solid(&[Move(6.6, 4.6), Line(15.8, 10.0), Line(6.6, 15.4), Close])?,
        glyph::PAUSE => {
            pen.block(5.2, 4.2, 3.6, 11.6, 1.2);
            pen.block(11.2, 4.2, 3.6, 11.6, 1.2);
        }
        glyph::PREVIOUS => {
            pen.solid(&[Move(10.4, 10.0), Line(16.6, 5.6), Line(16.6, 14.4), Close])?;
            pen.solid(&[Move(3.4, 10.0), Line(9.6, 5.6), Line(9.6, 14.4), Close])?;
        }
        glyph::NEXT => {
            pen.solid(&[Move(9.6, 10.0), Line(3.4, 5.6), Line(3.4, 14.4), Close])?;
            pen.solid(&[Move(16.6, 10.0), Line(10.4, 5.6), Line(10.4, 14.4), Close])?;
        }
        glyph::MUSIC => {
            pen.line(&[
                Move(8.0, 14.8),
                Line(8.0, 5.4),
                Line(16.0, 3.6),
                Line(16.0, 13.2),
            ])?;
            pen.dot(6.1, 14.8, 2.3);
            pen.dot(14.1, 13.2, 2.3);
        }
        glyph::BACK => pen.line(&[Move(12.2, 4.4), Line(6.6, 10.0), Line(12.2, 15.6)])?,
        glyph::LOCK => {
            pen.frame(4.4, 9.0, 11.2, 8.2, 2.2);
            pen.line(&[
                Move(6.9, 9.0),
                Line(6.9, 6.3),
                Arc(3.1, 13.1, 6.3, true),
                Line(13.1, 9.0),
            ])?;
        }
        glyph::APPS => {
            // Four small tiles.
            for (x, y) in [(3.6, 3.6), (11.2, 3.6), (3.6, 11.2), (11.2, 11.2)] {
                pen.frame(x, y, 5.2, 5.2, 1.6);
            }
        }
        glyph::CHECK => pen.line(&[Move(4.4, 10.6), Line(8.4, 14.6), Line(15.6, 5.8)])?,
        glyph::MIC => {
            pen.frame(7.4, 2.4, 5.2, 9.8, 2.6);
            pen.line(&[Move(4.6, 9.6), Arc(5.4, 15.4, 9.6, false)])?;
            pen.line(&[Move(10.0, 15.0), Line(10.0, 17.6)])?;
            pen.line(&[Move(7.2, 17.6), Line(12.8, 17.6)])?;
        }
        glyph::SETTINGS => {
            // A hexagonal nut.
            let mut nut = Vec::with_capacity(7);
            for i in 0..6 {
                let a = (i as f32 * 60.0 + 30.0).to_radians();
                let (x, y) = (10.0 + a.cos() * 7.6, 10.0 + a.sin() * 7.6);
                nut.push(if i == 0 { Move(x, y) } else { Line(x, y) });
            }
            nut.push(Close);
            pen.line(&nut)?;
            pen.ring(10.0, 10.0, 2.6);
        }
        glyph::SNIP => {
            // Four corners of a capture frame.
            pen.line(&[
                Move(3.6, 7.4),
                Line(3.6, 5.6),
                Quad(3.6, 3.6, 5.6, 3.6),
                Line(7.4, 3.6),
            ])?;
            pen.line(&[
                Move(12.6, 3.6),
                Line(14.4, 3.6),
                Quad(16.4, 3.6, 16.4, 5.6),
                Line(16.4, 7.4),
            ])?;
            pen.line(&[
                Move(16.4, 12.6),
                Line(16.4, 14.4),
                Quad(16.4, 16.4, 14.4, 16.4),
                Line(12.6, 16.4),
            ])?;
            pen.line(&[
                Move(7.4, 16.4),
                Line(5.6, 16.4),
                Quad(3.6, 16.4, 3.6, 14.4),
                Line(3.6, 12.6),
            ])?;
            pen.dot(10.0, 10.0, 1.5);
        }
        glyph::AWAKE => {
            // A cup, with steam.
            pen.line(&[
                Move(4.2, 8.4),
                Line(13.4, 8.4),
                Line(13.4, 12.6),
                Quad(13.4, 16.6, 9.8, 16.6),
                Line(7.8, 16.6),
                Quad(4.2, 16.6, 4.2, 12.6),
                Close,
            ])?;
            pen.line(&[
                Move(13.4, 9.8),
                Quad(17.0, 9.8, 17.0, 11.8),
                Quad(17.0, 13.8, 13.4, 13.8),
            ])?;
            pen.line(&[Move(7.2, 3.2), Line(7.2, 5.6)])?;
            pen.line(&[Move(10.4, 3.2), Line(10.4, 5.6)])?;
        }
        glyph::BELL => {
            pen.line(&[
                Move(4.8, 14.2),
                Quad(6.2, 12.6, 6.2, 9.6),
                Arc(3.8, 13.8, 9.6, true),
                Quad(13.8, 12.6, 15.2, 14.2),
                Close,
            ])?;
            pen.line(&[Move(8.6, 16.6), Quad(10.0, 17.8, 11.4, 16.6)])?;
            pen.line(&[Move(10.0, 4.0), Line(10.0, 5.6)])?;
        }
        glyph::TIMER => {
            // A stopwatch: the case, its crown and one hand.
            pen.line(&[
                Move(10.0, 5.6),
                Arc(5.6, 10.0, 16.8, true),
                Arc(5.6, 10.0, 5.6, true),
            ])?;
            pen.line(&[Move(8.4, 3.0), Line(11.6, 3.0)])?;
            pen.line(&[Move(10.0, 11.2), Line(10.0, 8.2)])?;
        }
        glyph::CLOSE => {
            pen.line(&[Move(5.4, 5.4), Line(14.6, 14.6)])?;
            pen.line(&[Move(14.6, 5.4), Line(5.4, 14.6)])?;
        }
        glyph::AIRPLANE => {
            pen.line(&[Move(10.0, 2.8), Line(10.0, 16.6)])?;
            pen.line(&[Move(3.0, 12.0), Line(10.0, 7.4), Line(17.0, 12.0)])?;
            pen.line(&[Move(7.0, 17.4), Line(10.0, 15.2), Line(13.0, 17.4)])?;
        }
        glyph::HOTSPOT => {
            // A dot sending in both directions.
            pen.dot(10.0, 10.0, 1.5);
            pen.line(&[Move(6.6, 6.6), Arc(4.8, 6.6, 13.4, false)])?;
            pen.line(&[Move(13.4, 6.6), Arc(4.8, 13.4, 13.4, true)])?;
            pen.line(&[Move(4.1, 4.1), Arc(8.34, 4.1, 15.9, false)])?;
            pen.line(&[Move(15.9, 4.1), Arc(8.34, 15.9, 15.9, true)])?;
        }
        glyph::SAVER => {
            // A leaf.
            pen.line(&[
                Move(4.4, 15.6),
                Quad(3.6, 4.6, 15.6, 4.4),
                Quad(16.4, 15.4, 4.4, 15.6),
                Close,
            ])?;
            pen.line(&[Move(4.4, 15.6), Line(11.0, 9.0)])?;
        }
        glyph::NIGHT => {
            // A crescent.
            pen.line(&[
                Move(12.6, 3.9),
                Arc(6.8, 2.8, 10.0, false),
                Arc(6.8, 12.6, 16.1, false),
                Quad(6.8, 10.0, 12.6, 3.9),
                Close,
            ])?;
        }
        glyph::NEARBY => {
            // An arrow leaving a tray.
            pen.line(&[
                Move(4.2, 11.4),
                Line(4.2, 16.2),
                Line(15.8, 16.2),
                Line(15.8, 11.4),
            ])?;
            pen.line(&[Move(10.0, 12.6), Line(10.0, 3.4)])?;
            pen.line(&[Move(6.6, 6.6), Line(10.0, 3.2), Line(13.4, 6.6)])?;
        }
        glyph::PROJECT => {
            // A screen, and the way out to another.
            pen.frame(2.4, 5.6, 9.6, 8.0, 1.6);
            pen.line(&[Move(14.0, 9.6), Line(17.8, 9.6)])?;
            pen.line(&[Move(15.8, 7.6), Line(17.8, 9.6), Line(15.8, 11.6)])?;
            pen.line(&[Move(5.0, 16.0), Line(9.4, 16.0)])?;
        }
        glyph::CAST => {
            // A screen with waves from its corner.
            pen.line(&[
                Move(3.4, 7.4),
                Line(3.4, 5.4),
                Quad(3.4, 4.2, 4.6, 4.2),
                Line(15.4, 4.2),
                Quad(16.6, 4.2, 16.6, 5.4),
                Line(16.6, 14.6),
                Quad(16.6, 15.8, 15.4, 15.8),
                Line(12.0, 15.8),
            ])?;
            pen.dot(3.9, 15.3, 1.1);
            pen.line(&[Move(3.4, 12.2), Arc(3.6, 7.0, 15.8, true)])?;
            pen.line(&[Move(3.4, 9.6), Arc(6.2, 9.6, 15.8, true)])?;
        }
        glyph::ACCESS => {
            // A figure with open arms.
            pen.ring(10.0, 4.4, 1.7);
            pen.line(&[Move(4.4, 8.2), Line(15.6, 8.2)])?;
            pen.line(&[Move(10.0, 8.2), Line(10.0, 12.2)])?;
            pen.line(&[Move(6.8, 17.4), Line(10.0, 12.2), Line(13.2, 17.4)])?;
        }
        glyph::CAPTIONS => {
            pen.frame(2.6, 4.6, 14.8, 10.8, 2.2);
            pen.line(&[Move(5.6, 9.0), Line(8.8, 9.0)])?;
            pen.line(&[Move(11.2, 9.0), Line(14.4, 9.0)])?;
            pen.line(&[Move(5.6, 12.0), Line(11.6, 12.0)])?;
        }
        glyph::FOCUS => {
            pen.ring(10.0, 10.0, 7.2);
            pen.line(&[Move(6.6, 10.0), Line(13.4, 10.0)])?;
        }
        glyph::DISPLAY => {
            pen.frame(3.0, 3.8, 14.0, 9.6, 1.6);
            pen.line(&[Move(10.0, 13.4), Line(10.0, 16.4)])?;
            pen.line(&[Move(6.8, 16.4), Line(13.2, 16.4)])?;
        }
        _ => return Ok(false),
    }
    Ok(true)
}
