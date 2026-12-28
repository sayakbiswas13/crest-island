//! The glass the bar and its drop-downs are made of: Windows' live blur of
//! what is behind the window, under one even dark veil. It is the material
//! of Crest Dock's menus (asked for by the user on 2026-12-26 so the two
//! match): no outline and no shadow, a touch lighter at the top.
//!
//! The veil is thicker than the dock's so that text reads over a bright
//! window; over a dark one the two look alike.
//! With transparency switched off in Windows the surfaces are solid.

use std::sync::atomic::{AtomicBool, Ordering};

use windows::core::{Interface, Result};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_USE_HOSTBACKDROPBRUSH};
use windows::UI::Color;
use windows::UI::Composition::{
    CompositionRoundedRectangleGeometry, Compositor, SpriteVisual, Visual,
};
use windows_core::BOOL;
use windows_numerics::Vector2;

use crate::surface::color;
use crate::theme::Theme;

static ON: AtomicBool = AtomicBool::new(true);

/// Glass or solid surfaces. Set once at start, before any scene is built.
pub fn set_enabled(on: bool) {
    ON.store(on, Ordering::Relaxed);
}

pub fn enabled() -> bool {
    ON.load(Ordering::Relaxed)
}

/// One colour stop: how far down (0 top, 1 bottom) and alpha, red, green, blue.
pub type Stop = (f32, [u8; 4]);

/// The veil over the blur, top to bottom. Over a dark background it gives
/// the tone of the dock's plate (about 0x1E over black, as the dock's thin
/// grey veil does); it is thicker than the dock's because these surfaces
/// carry text: with the dock's own veil, text over a white window could not
/// be read (seen in a capture). `CREST_ISLAND_VEIL=plate` shows the dock's
/// veil itself, for comparing.
pub fn veil() -> [Stop; 4] {
    let grey = |level: u8, alpha: u8| [alpha, level, level, level.saturating_add(4)];
    if std::env::var_os("CREST_ISLAND_VEIL").is_some_and(|v| v == "plate") {
        return [
            (0.0, grey(0x74, 0x3A)),
            (0.4, grey(0x6C, 0x38)),
            (0.75, grey(0x62, 0x38)),
            (1.0, grey(0x54, 0x3C)),
        ];
    }
    [
        (0.0, grey(0x2E, 0xB2)),
        (0.4, grey(0x2C, 0xB4)),
        (0.75, grey(0x2A, 0xB6)),
        (1.0, grey(0x27, 0xB8)),
    ]
}

/// Let `hwnd` show the system's blur through a host backdrop brush.
/// https://learn.microsoft.com/windows/win32/api/dwmapi/ne-dwmapi-dwmwindowattribute
pub fn window(hwnd: HWND) {
    let on = BOOL(1);
    // SAFETY: the value is a BOOL of the size given; a refusal only means
    // the surfaces show without the blur.
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_HOSTBACKDROPBRUSH,
            (&raw const on).cast(),
            std::mem::size_of::<BOOL>() as u32,
        );
    }
}

/// Make `body` the glass: the blur as its own brush and the veil as a child
/// that always covers it. Solid when glass is off.
pub fn dress(c: &Compositor, body: &SpriteVisual) -> Result<()> {
    if !enabled() {
        return body.SetBrush(&c.CreateColorBrushWithColor(color(Theme::DARK.surface))?);
    }
    body.SetBrush(&c.CreateHostBackdropBrush()?)?;
    let brush = c.CreateLinearGradientBrush()?;
    brush.SetStartPoint(Vector2 { x: 0.5, y: 0.0 })?;
    brush.SetEndPoint(Vector2 { x: 0.5, y: 1.0 })?;
    for (at, [a, r, g, b]) in veil() {
        let stop = c.CreateColorGradientStopWithOffsetAndColor(
            at,
            Color {
                A: a,
                R: r,
                G: g,
                B: b,
            },
        )?;
        brush.ColorStops()?.Append(&stop)?;
    }
    let veil = c.CreateSpriteVisual()?;
    veil.SetRelativeSizeAdjustment(Vector2 { x: 1.0, y: 1.0 })?;
    veil.SetBrush(&brush)?;
    body.Children()?.InsertAtTop(&veil)
}

/// A drop-down's glass body: `size` across, cut to `outline`.
pub fn body(
    c: &Compositor,
    size: Vector2,
    outline: &CompositionRoundedRectangleGeometry,
) -> Result<Visual> {
    let body = c.CreateSpriteVisual()?;
    body.SetSize(size)?;
    body.SetClip(&c.CreateGeometricClipWithGeometry(outline)?)?;
    dress(c, &body)?;
    body.cast()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_veil_is_even_and_shows_what_is_behind() {
        let stops = veil();
        assert_eq!((stops[0].0, stops[3].0), (0.0, 1.0));
        assert!(stops.windows(2).all(|w| w[0].0 < w[1].0));
        // Never opaque: what is behind always shows through.
        assert!(stops.iter().all(|(_, c)| c[0] < 0xC0));
        // Neighbouring stops differ only a little: no band.
        for pair in stops.windows(2) {
            let (a, b) = (pair[0].1, pair[1].1);
            assert!(a[1].abs_diff(b[1]) <= 0x10 && a[0].abs_diff(b[0]) <= 8);
        }
        // A touch lighter at the top than at the bottom.
        assert!(stops[0].1[1] > stops[3].1[1]);
    }

    #[test]
    fn text_reads_on_the_veil_even_over_white() {
        use crate::theme::{Rgba, Theme};
        // The blur averages what is behind, so pure white is the worst
        // case. 3:1 is the minimum for large or bold text; body text over
        // pure white is below the 4.5:1 it has over anything darker.
        for (_, [a, r, g, b]) in veil() {
            let k = f32::from(a) / 255.0;
            let mix = |c: u8| f32::from(c) / 255.0 * k + (1.0 - k);
            let behind = Rgba {
                r: mix(r),
                g: mix(g),
                b: mix(b),
                a: 1.0,
            };
            assert!(Theme::DARK.text.contrast(behind) >= 3.0);
        }
    }
}
