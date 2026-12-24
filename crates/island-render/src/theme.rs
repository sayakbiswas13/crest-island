//! Colours and type. One accent, near-black surface.

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rgba {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Rgba {
    pub const fn rgb(hex: u32) -> Self {
        Self {
            r: ((hex >> 16) & 0xFF) as f32 / 255.0,
            g: ((hex >> 8) & 0xFF) as f32 / 255.0,
            b: (hex & 0xFF) as f32 / 255.0,
            a: 1.0,
        }
    }

    pub const fn with_alpha(self, a: f32) -> Self {
        Self { a, ..self }
    }

    /// WCAG relative luminance (sRGB).
    pub fn luminance(self) -> f32 {
        fn lin(c: f32) -> f32 {
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        }
        0.2126 * lin(self.r) + 0.7152 * lin(self.g) + 0.0722 * lin(self.b)
    }

    /// WCAG contrast ratio between two opaque colours, 1.0..=21.0.
    pub fn contrast(self, other: Rgba) -> f32 {
        let (a, b) = (self.luminance(), other.luminance());
        let (hi, lo) = if a > b { (a, b) } else { (b, a) };
        (hi + 0.05) / (lo + 0.05)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Theme {
    /// Bar and panel body.
    pub surface: Rgba,
    /// Activity chip body, a step lighter than the bar it sits on.
    pub chip: Rgba,
    /// One-pixel inner edge highlight.
    pub edge: Rgba,
    pub accent: Rgba,
    pub text: Rgba,
    pub text_dim: Rgba,
    pub shadow_opacity: f32,
    pub font_family: &'static str,
}

impl Theme {
    pub const DARK: Theme = Theme {
        surface: Rgba::rgb(0x0B0B0D),
        chip: Rgba::rgb(0x1D1D22),
        edge: Rgba::rgb(0x34343A),
        accent: Rgba::rgb(0x63E6BE),
        text: Rgba::rgb(0xF4F4F6),
        text_dim: Rgba::rgb(0x9A9AA3),
        shadow_opacity: 0.42,
        font_family: "Segoe UI Variable Text",
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contrast_of_black_on_white_is_21() {
        let c = Rgba::rgb(0x000000).contrast(Rgba::rgb(0xFFFFFF));
        assert!((c - 21.0).abs() < 0.01);
    }

    #[test]
    fn theme_text_and_accent_meet_contrast_minimums_on_the_surface() {
        let t = Theme::DARK;
        assert!(t.text.contrast(t.surface) >= 7.0);
        assert!(t.text_dim.contrast(t.surface) >= 4.5);
        assert!(t.accent.contrast(t.surface) >= 4.5);
        // Dark glyphs drawn on an accent tile.
        assert!(t.surface.contrast(t.accent) >= 4.5);
    }

    #[test]
    fn theme_text_and_accent_meet_contrast_minimums_on_a_chip() {
        let t = Theme::DARK;
        assert!(t.text.contrast(t.chip) >= 7.0);
        assert!(t.text_dim.contrast(t.chip) >= 4.5);
        assert!(t.accent.contrast(t.chip) >= 4.5);
    }
}
