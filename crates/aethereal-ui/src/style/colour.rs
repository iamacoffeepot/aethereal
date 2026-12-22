//! A colour as a style writes it (ADR-0056: Styles are Rust items): its sRGB channels from 0 to 255, as a colour picker
//! shows them, turned into the linear light the renderer's colours are in, plus WCAG-2.1 luminance, alpha compositing,
//! contrast ratio, and perceptual sRGB separation helpers shared by screen auditing and theme tests.

use aethereal_render::text::Colour;

/// The opaque colour whose sRGB channels are `red`, `green`, and `blue`, each from 0 to 255: what a style's
/// `rgb(232, 217, 160)` names.
#[must_use]
pub fn rgb(red: u8, green: u8, blue: u8) -> Colour {
    rgba(red, green, blue, u8::MAX)
}

/// The colour whose sRGB channels are `red`, `green`, and `blue`, and whose alpha is `alpha`, each from 0 to 255: what a
/// style's `rgba(…)`, or its `"#rrggbbaa"`, names. Alpha is a coverage, not a light, so it is not decoded.
#[must_use]
pub fn rgba(red: u8, green: u8, blue: u8, alpha: u8) -> Colour {
    Colour { red: linear(red), green: linear(green), blue: linear(blue), alpha: f32::from(alpha) / 255.0 }
}

/// Relative luminance of a linear-light [`Colour`] (`0.0` for black, `1.0` for white) per WCAG 2.1.
#[must_use]
pub fn relative_luminance(colour: Colour) -> f32 {
    let red = colour.red.clamp(0.0, 1.0);
    let green = colour.green.clamp(0.0, 1.0);
    let blue = colour.blue.clamp(0.0, 1.0);
    0.0722_f32.mul_add(blue, 0.7152_f32.mul_add(green, 0.2126 * red)).clamp(0.0, 1.0)
}

/// Composites `foreground` over `background` using standard linear-light source-over alpha blending.
#[must_use]
pub fn composite_over(foreground: Colour, background: Colour) -> Colour {
    let fg_alpha = foreground.alpha.clamp(0.0, 1.0);
    if fg_alpha <= 0.0 {
        return background;
    }
    if fg_alpha >= 1.0 {
        return Colour { alpha: 1.0, ..foreground };
    }
    let bg_alpha = background.alpha.clamp(0.0, 1.0);
    let out_alpha = fg_alpha + bg_alpha * (1.0 - fg_alpha);
    if out_alpha <= 0.0 {
        return Colour::CLEAR;
    }
    let blend = |fg: f32, bg: f32| (bg * bg_alpha).mul_add(1.0 - fg_alpha, fg * fg_alpha) / out_alpha;
    Colour {
        red: blend(foreground.red, background.red),
        green: blend(foreground.green, background.green),
        blue: blend(foreground.blue, background.blue),
        alpha: out_alpha,
    }
}

/// WCAG 2.1 luminance contrast ratio between two colours (`1.0` for identical luminance, `21.0` for black on white).
#[must_use]
pub fn contrast_ratio(first: Colour, second: Colour) -> f32 {
    let lum_first = relative_luminance(first);
    let lum_second = relative_luminance(second);
    let lighter = lum_first.max(lum_second);
    let darker = lum_first.min(lum_second);
    (lighter + 0.05) / (darker + 0.05)
}

/// Euclidean perceptual distance between two linear-light colours in gamma-encoded sRGB space (`0.0..=sqrt(3)`).
///
/// Measuring separation in sRGB rather than linear light preserves dark-theme surface elevation steps (where linear
/// luminance values are compressed near zero).
#[must_use]
pub fn perceptual_distance(first: Colour, second: Colour) -> f32 {
    let dr = srgb_encoded(first.red) - srgb_encoded(second.red);
    let dg = srgb_encoded(first.green) - srgb_encoded(second.green);
    let db = srgb_encoded(first.blue) - srgb_encoded(second.blue);
    db.mul_add(db, dg.mul_add(dg, dr * dr)).sqrt()
}

/// An sRGB channel from 0 to 255, in linear light from 0 to 1: the sRGB transfer function undone.
fn linear(channel: u8) -> f32 {
    let encoded = f32::from(channel) / 255.0;
    let dark = encoded <= 0.040_45;
    if dark {
        encoded / 12.92
    } else {
        ((encoded + 0.055) / 1.055).powf(2.4)
    }
}

/// Gamma-encodes one linear-light channel (`0.0..=1.0`) back into sRGB (`0.0..=1.0`).
fn srgb_encoded(channel: f32) -> f32 {
    let clamped = channel.clamp(0.0, 1.0);
    if clamped <= 0.003_130_8 {
        clamped * 12.92
    } else {
        1.055_f32.mul_add(clamped.powf(1.0 / 2.4), -0.055)
    }
}
