//! Studio colour picking primitives and composites: pure HSV ↔ sRGB ↔ hex conversion ([`Hsva`], [`hsv_to_colour`],
//! [`colour_to_hsv`], [`parse_hex_colour`], [`format_hex_colour`]), [`ColorSwatch`], interactive 2D saturation-value
//! canvas ([`ColorPlane`]), hue and alpha strips ([`ColorHueBar`], [`ColorAlphaBar`]), and the complete
//! [`ColorPicker`] / [`ColorSwatchPicker`] composites (ADR-0060).

use super::{Fill, Tone, paint};
use crate::palette::{Ink, Palette, Surface};
use crate::styles::{
    DIVIDER_PIXELS, RADIUS_CONTROL_PIXELS, Spacing, button, gap, mono_small, pad, popover_surface, surfaced,
};
use aethereal_data::{Plain, Str, text};
use aethereal_math::{Rect2, Vec2};
use aethereal_render::draw_list::Pointer;
use aethereal_render::text::Colour;
use aethereal_ui::prelude::*;
use aethereal_ui::widgets::ring;
use aethereal_ui::{
    Arrange, Draws, Event, Handed, Hears, Input, Key, KeyCode, Laid, Measuring, Offer, Offered, Pointing, Quad, Raises,
    Raising, Sample, Stateless, Style, Used, Widget, is_carry_tag, rgba,
};
use aethereal_window::{Button as MouseButton, Cursor};

/// Number of horizontal columns rendered in the 2D saturation-value gradient grid.
const PLANE_COLUMNS: u16 = 24;

/// Number of vertical rows rendered in the 2D saturation-value gradient grid.
const PLANE_ROWS: u16 = 18;

/// Number of horizontal segments rendered across the 360-degree hue strip.
const HUE_SEGMENTS: u16 = 36;

/// Number of horizontal segments rendered across the alpha gradient strip.
const ALPHA_SEGMENTS: u16 = 24;

/// Default logical width of the 2D saturation-value plane.
const DEFAULT_PLANE_WIDTH_PIXELS: f32 = 224.0;

/// Default logical height of the 2D saturation-value plane.
const DEFAULT_PLANE_HEIGHT_PIXELS: f32 = 144.0;

/// Default logical height of the hue and alpha bars (exceeds the 16px minimum interactive hit target).
const DEFAULT_BAR_HEIGHT_PIXELS: f32 = 20.0;

/// Default logical side of a standalone [`ColorSwatch`].
const DEFAULT_SWATCH_PIXELS: f32 = 24.0;

/// Logical size of each checkerboard square drawn behind translucent colours.
const CHECKER_TILE_PIXELS: f32 = 6.0;

/// Keyboard step size for saturation and value on [`ColorPlane`].
const PLANE_KEY_STEP: f32 = 0.05;

/// Keyboard step size in degrees for [`ColorHueBar`].
const HUE_KEY_STEP_DEGREES: f32 = 5.0;

/// Keyboard step size for [`ColorAlphaBar`].
const ALPHA_KEY_STEP: f32 = 0.05;

/// Keys heard by [`ColorPlane`].
const PLANE_KEYS: &[&str] = &[
    KeyCode::ArrowLeft.as_str(),
    KeyCode::ArrowRight.as_str(),
    KeyCode::ArrowUp.as_str(),
    KeyCode::ArrowDown.as_str(),
];

/// Keys heard by horizontal bars ([`ColorHueBar`] and [`ColorAlphaBar`]).
const BAR_KEYS: &[&str] =
    &[KeyCode::ArrowLeft.as_str(), KeyCode::ArrowRight.as_str(), KeyCode::Home.as_str(), KeyCode::End.as_str()];

/// Hue, saturation, value, and alpha in sRGB space (`hue` in `0.0..360.0`, others in `0.0..=1.0`).
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
#[kind(name = "lattice.hsva")]
pub struct Hsva {
    pub hue: f32,
    pub saturation: f32,
    pub value: f32,
    pub alpha: f32,
}

impl Hsva {
    /// Clamps saturation, value, and alpha to `0.0..=1.0` and wraps hue into `0.0..360.0`.
    #[must_use]
    pub fn normalized(self) -> Self {
        let wrapped_hue = if self.hue.is_finite() {
            self.hue.rem_euclid(360.0)
        } else {
            0.0
        };
        let saturation = if self.saturation.is_finite() {
            self.saturation.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let value = if self.value.is_finite() {
            self.value.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let alpha = if self.alpha.is_finite() {
            self.alpha.clamp(0.0, 1.0)
        } else {
            1.0
        };

        Self { hue: wrapped_hue, saturation, value, alpha }
    }
}

/// Converts a single sRGB channel (`0.0..=1.0`) into linear light per IEC 61966-2-1.
fn srgb_to_linear(channel: f32) -> f32 {
    let clamped = channel.clamp(0.0, 1.0);
    if clamped <= 0.040_45 {
        return clamped / 12.92;
    }

    ((clamped + 0.055) / 1.055).powf(2.4)
}

/// Converts a single linear-light channel (`0.0..=1.0`) into sRGB (`0.0..=1.0`) per IEC 61966-2-1.
fn linear_to_srgb(channel: f32) -> f32 {
    let clamped = channel.clamp(0.0, 1.0);
    if clamped <= 0.003_130_8 {
        return 12.92 * clamped;
    }

    1.055_f32.mul_add(clamped.powf(1.0 / 2.4), -0.055).clamp(0.0, 1.0)
}

/// Converts an sRGB [`Hsva`] colour into a linear-light renderer [`Colour`].
#[must_use]
pub fn hsv_to_colour(hsv: Hsva) -> Colour {
    let Hsva { hue, saturation, value, alpha } = hsv.normalized();
    let chroma = value * saturation;
    let sector = hue / 60.0;
    let secondary = chroma * (1.0 - ((sector % 2.0) - 1.0).abs());
    let (red_prime, green_prime, blue_prime) = if sector < 1.0 {
        (chroma, secondary, 0.0)
    } else if sector < 2.0 {
        (secondary, chroma, 0.0)
    } else if sector < 3.0 {
        (0.0, chroma, secondary)
    } else if sector < 4.0 {
        (0.0, secondary, chroma)
    } else if sector < 5.0 {
        (secondary, 0.0, chroma)
    } else {
        (chroma, 0.0, secondary)
    };
    let match_value = value - chroma;
    let red = srgb_to_linear(red_prime + match_value);
    let green = srgb_to_linear(green_prime + match_value);
    let blue = srgb_to_linear(blue_prime + match_value);

    Colour { red, green, blue, alpha }
}

/// Converts a linear-light renderer [`Colour`] into sRGB [`Hsva`].
#[must_use]
pub fn colour_to_hsv(colour: Colour) -> Hsva {
    let red = linear_to_srgb(colour.red);
    let green = linear_to_srgb(colour.green);
    let blue = linear_to_srgb(colour.blue);
    let maximum = red.max(green).max(blue);
    let minimum = red.min(green).min(blue);
    let delta = maximum - minimum;
    let hue = if delta <= 1e-6 {
        0.0
    } else if (maximum - red).abs() <= 1e-6 {
        60.0 * (((green - blue) / delta).rem_euclid(6.0))
    } else if (maximum - green).abs() <= 1e-6 {
        60.0 * (((blue - red) / delta) + 2.0)
    } else {
        60.0 * (((red - green) / delta) + 4.0)
    };
    let saturation = if maximum <= 1e-6 {
        0.0
    } else {
        (delta / maximum).clamp(0.0, 1.0)
    };
    let alpha = colour.alpha.clamp(0.0, 1.0);

    Hsva { hue: hue.rem_euclid(360.0), saturation, value: maximum.clamp(0.0, 1.0), alpha }
}

/// Quantizes a linear-light [`Colour`] to 8-bit sRGB channels `[red, green, blue, alpha]`.
#[must_use]
pub fn colour_to_srgb_bytes(colour: Colour) -> [u8; 4] {
    let quantize = |unit: f32| -> u8 {
        // Clamped to 0..=255 before rounding so the cast is exact.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let byte = (unit.clamp(0.0, 1.0) * 255.0).round() as u8;
        byte
    };

    [
        quantize(linear_to_srgb(colour.red)),
        quantize(linear_to_srgb(colour.green)),
        quantize(linear_to_srgb(colour.blue)),
        quantize(colour.alpha),
    ]
}

/// Parses a hex colour string (`#RGB`, `#RGBA`, `#RRGGBB`, or `#RRGGBBAA`, leading `#` optional) into linear-light
/// [`Colour`].
#[must_use]
pub fn parse_hex_colour(input: &str) -> Option<Colour> {
    let trimmed = input.trim();
    let digits = trimmed.strip_prefix('#').unwrap_or(trimmed);
    let bytes = digits.as_bytes();
    let (red, green, blue, alpha) = match bytes.len() {
        3 => (hex_nibble_doubled(bytes[0])?, hex_nibble_doubled(bytes[1])?, hex_nibble_doubled(bytes[2])?, u8::MAX),
        4 => (
            hex_nibble_doubled(bytes[0])?,
            hex_nibble_doubled(bytes[1])?,
            hex_nibble_doubled(bytes[2])?,
            hex_nibble_doubled(bytes[3])?,
        ),
        6 => (hex_pair(bytes[0], bytes[1])?, hex_pair(bytes[2], bytes[3])?, hex_pair(bytes[4], bytes[5])?, u8::MAX),
        8 => (
            hex_pair(bytes[0], bytes[1])?,
            hex_pair(bytes[2], bytes[3])?,
            hex_pair(bytes[4], bytes[5])?,
            hex_pair(bytes[6], bytes[7])?,
        ),
        _ => return None,
    };

    Some(rgba(red, green, blue, alpha))
}

/// Formats a linear-light [`Colour`] as uppercase `#RRGGBB` or `#RRGGBBAA` without heap allocation.
#[must_use]
pub fn format_hex_colour(colour: Colour, include_alpha: bool) -> Str {
    let [red, green, blue, alpha] = colour_to_srgb_bytes(colour);
    if include_alpha {
        text!("#{red:02X}{green:02X}{blue:02X}{alpha:02X}")
    } else {
        text!("#{red:02X}{green:02X}{blue:02X}")
    }
}

/// Decodes one ASCII hex digit into `0..=15`.
const fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// Decodes one short-form hex nibble (`F` -> `0xFF`).
const fn hex_nibble_doubled(byte: u8) -> Option<u8> {
    match hex_nibble(byte) {
        Some(nibble) => Some((nibble << 4) | nibble),
        None => None,
    }
}

/// Decodes two ASCII hex digits into one byte.
const fn hex_pair(high: u8, low: u8) -> Option<u8> {
    let Some(hi) = hex_nibble(high) else {
        return None;
    };
    let Some(lo) = hex_nibble(low) else {
        return None;
    };

    Some((hi << 4) | lo)
}

/// Resolves one offered layout axis against a widget's preferred default length in physical pixels.
const fn measure_axis(offered: Offered, default_pixels: f32) -> f32 {
    match offered {
        Offered::Exactly(pixels) => pixels,
        Offered::AtMost(pixels) => default_pixels.min(pixels),
        Offered::MinContent | Offered::MaxContent => default_pixels,
    }
}

/// Paints a subtle 2-tone checkerboard filling `rect` behind translucent swatches and alpha bars.
fn paint_checkerboard(draws: &mut Draws<'_, '_>, rect: Rect2, clip: Rect2, scale: f32, light: Colour, dark: Colour) {
    let tile = (CHECKER_TILE_PIXELS * scale).round().max(2.0);
    if rect.width() <= 0.0 || rect.height() <= 0.0 {
        return;
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let rows = ((rect.height() / tile).ceil() as u16).min(128);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let columns = ((rect.width() / tile).ceil() as u16).min(128);
    let mut fills = Vec::with_capacity(usize::from(rows) * usize::from(columns));
    for row in 0..rows {
        let y0 = f32::from(row).mul_add(tile, rect.min.y);
        let y1 = (y0 + tile).min(rect.max.y);
        for column in 0..columns {
            let x0 = f32::from(column).mul_add(tile, rect.min.x);
            let x1 = (x0 + tile).min(rect.max.x);
            let colour = if (row + column).is_multiple_of(2) {
                light
            } else {
                dark
            };
            let area = Rect2 { min: Vec2::new(x0, y0), max: Vec2::new(x1, y1) };
            fills.push(Fill { area, colour });
        }
    }
    paint(draws, fills, clip);
}

/// Draws a crisp 1px outer frame around `rect` without altering the interior fill.
fn draw_frame(draws: &mut Draws<'_, '_>, rect: Rect2, clip: Rect2, border_colour: Colour, radius: f32, scale: f32) {
    draws.quad(Quad {
        rect,
        clip,
        colour: Colour::CLEAR,
        border_width: (DIVIDER_PIXELS * scale).max(1.0),
        border_colour,
        radius: radius * scale,
        sample: Sample::Solid,
    });
}

/// Draws a high-contrast vertical thumb marker at horizontal fraction `fraction` (`0.0..=1.0`) along `rect`.
fn draw_bar_thumb(draws: &mut Draws<'_, '_>, rect: Rect2, clip: Rect2, fraction: f32, scale: f32) {
    let width = (6.0 * scale).round().max(4.0);
    let center_x = fraction.clamp(0.0, 1.0).mul_add(rect.width(), rect.min.x);
    let left = (center_x - width * 0.5).clamp(rect.min.x, (rect.max.x - width).max(rect.min.x));
    let thumb = Rect2::from_origin_size(Vec2::new(left, rect.min.y), Vec2::new(width, rect.height()));
    let dark_outline = Colour { red: 0.02, green: 0.02, blue: 0.02, alpha: 0.9 };
    draws.quad(Quad {
        rect: thumb,
        clip,
        colour: Colour::WHITE,
        border_width: (1.5 * scale).max(1.0),
        border_colour: dark_outline,
        radius: 2.0 * scale,
        sample: Sample::Solid,
    });
}

/// Compact bordered colour chip with a checkerboard backing whenever `colour.alpha < 1.0`.
///
/// Can stand alone in inspector rows or act as a `Popup` trigger for [`ColorPicker`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ColorSwatch {
    pub palette: Palette,
    pub colour: Colour,
    pub radius: f32,
}

impl ColorSwatch {
    /// Creates a swatch styled with `palette` displaying `colour`.
    #[must_use]
    pub const fn new(palette: Palette, colour: Colour) -> Self {
        Self { palette, colour, radius: 4.0 }
    }
}

impl Widget for ColorSwatch {
    type State = Stateless;

    fn arrange(&self) -> Arrange {
        Arrange::Leaf
    }

    fn measure(&self, _: &Style, measuring: &mut Measuring<'_>, offer: Offer) -> Vec2 {
        let side = DEFAULT_SWATCH_PIXELS * measuring.scale();

        Vec2::new(measure_axis(offer.width, side), measure_axis(offer.height, side))
    }

    fn draw(&self, _: &Stateless, _: &Style, laid: &Laid, draws: &mut Draws<'_, '_>) {
        if self.colour.alpha < 0.999 {
            let light = self.palette.surface(Surface::Raised);
            let dark = self.palette.surface(Surface::Deepest);
            paint_checkerboard(draws, laid.content, laid.clip, laid.scale, light, dark);
        }
        draws.quad(Quad {
            rect: laid.content,
            clip: laid.clip,
            colour: self.colour,
            border_width: (DIVIDER_PIXELS * laid.scale).max(1.0),
            border_colour: self.palette.ink(Ink::Faint),
            radius: self.radius * laid.scale,
            sample: Sample::Solid,
        });
    }
}

/// Drag interaction state shared by [`ColorPlane`], [`ColorHueBar`], and [`ColorAlphaBar`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Plain)]
#[kind(name = "lattice.color_drag")]
pub struct ColorDragging {
    pub hovered: bool,
    pub dragging: bool,
}

/// Interactive 2D Saturation-Value gradient canvas raising live `change(Colour)` on drag and `commit(Colour)` on
/// release.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ColorPlane<E> {
    pub hue: f32,
    pub saturation: f32,
    pub value: f32,
    pub alpha: f32,
    pub border_colour: Colour,
    pub change: E,
    pub commit: Raises<E>,
}

impl<E: Event> Raising for ColorPlane<E> {
    type Event = E;
}

impl<E> ColorPlane<E> {
    /// Maps a widget-local pointer point `at` inside `laid` to a picked [`Colour`].
    fn colour_at(&self, at: Vec2, laid: &Laid) -> Colour {
        let width = laid.content.width().max(1.0);
        let height = laid.content.height().max(1.0);
        let saturation = ((at.x - laid.content.min.x) / width).clamp(0.0, 1.0);
        let value = (1.0 - (at.y - laid.content.min.y) / height).clamp(0.0, 1.0);

        hsv_to_colour(Hsva { hue: self.hue, saturation, value, alpha: self.alpha })
    }
}

impl<E: Event> Widget for ColorPlane<E> {
    type State = ColorDragging;

    fn carries_tag(&self) -> bool {
        is_carry_tag::<E>()
    }

    fn arrange(&self) -> Arrange {
        Arrange::Leaf
    }

    fn measure(&self, _: &Style, measuring: &mut Measuring<'_>, offer: Offer) -> Vec2 {
        let scale = measuring.scale();
        let default_width = DEFAULT_PLANE_WIDTH_PIXELS * scale;
        let default_height = DEFAULT_PLANE_HEIGHT_PIXELS * scale;

        Vec2::new(measure_axis(offer.width, default_width), measure_axis(offer.height, default_height))
    }

    fn draw(&self, _: &ColorDragging, style: &Style, laid: &Laid, draws: &mut Draws<'_, '_>) {
        let rect = laid.content;
        if rect.width() <= 0.0 || rect.height() <= 0.0 {
            return;
        }
        let cell_width = rect.width() / f32::from(PLANE_COLUMNS);
        let cell_height = rect.height() / f32::from(PLANE_ROWS);
        let mut fills = Vec::with_capacity(usize::from(PLANE_COLUMNS) * usize::from(PLANE_ROWS));
        for row in 0..PLANE_ROWS {
            let value = 1.0 - (f32::from(row) + 0.5) / f32::from(PLANE_ROWS);
            let y0 = f32::from(row).mul_add(cell_height, rect.min.y);
            let y1 = if row + 1 == PLANE_ROWS {
                rect.max.y
            } else {
                y0 + cell_height
            };
            for column in 0..PLANE_COLUMNS {
                let saturation = (f32::from(column) + 0.5) / f32::from(PLANE_COLUMNS);
                let x0 = f32::from(column).mul_add(cell_width, rect.min.x);
                let x1 = if column + 1 == PLANE_COLUMNS {
                    rect.max.x
                } else {
                    x0 + cell_width
                };
                let colour = hsv_to_colour(Hsva { hue: self.hue, saturation, value, alpha: 1.0 });
                let area = Rect2 { min: Vec2::new(x0, y0), max: Vec2::new(x1, y1) };
                fills.push(Fill { area, colour });
            }
        }
        paint(draws, fills, laid.clip);
        draw_frame(draws, rect, laid.clip, self.border_colour, 2.0, laid.scale);

        let marker_x = self.saturation.clamp(0.0, 1.0).mul_add(rect.width(), rect.min.x);
        let marker_y = (1.0 - self.value.clamp(0.0, 1.0)).mul_add(rect.height(), rect.min.y);
        let outer_side = (12.0 * laid.scale).round().max(8.0);
        let outer_origin = Vec2::new(marker_x - outer_side * 0.5, marker_y - outer_side * 0.5);
        let outer = Rect2::from_origin_size(outer_origin, Vec2::splat(outer_side));
        let dark_outline = Colour { red: 0.02, green: 0.02, blue: 0.02, alpha: 0.92 };
        draws.quad(Quad {
            rect: outer,
            clip: laid.clip,
            colour: Colour::CLEAR,
            border_width: (2.0 * laid.scale).max(1.0),
            border_colour: dark_outline,
            radius: outer_side * 0.5,
            sample: Sample::Solid,
        });
        let inner_side = 3.0_f32.mul_add(-laid.scale, outer_side).max(4.0);
        let inner_origin = Vec2::new(marker_x - inner_side * 0.5, marker_y - inner_side * 0.5);
        let inner = Rect2::from_origin_size(inner_origin, Vec2::splat(inner_side));
        draws.quad(Quad {
            rect: inner,
            clip: laid.clip,
            colour: Colour::CLEAR,
            border_width: (1.5 * laid.scale).max(1.0),
            border_colour: Colour::WHITE,
            radius: inner_side * 0.5,
            sample: Sample::Solid,
        });
        ring(style, laid, draws);
    }

    fn pointer(&self, state: &ColorDragging) -> Pointer {
        if state.dragging {
            Pointer::Blocks(Cursor::Grabbing)
        } else {
            Pointer::Blocks(Cursor::Grab)
        }
    }

    fn focusable(&self) -> bool {
        true
    }

    fn hears(&self) -> Hears {
        Hears::Keys(PLANE_KEYS)
    }

    fn pointed(&self, state: &mut ColorDragging, pointing: Pointing, input: &mut Input<'_, '_>) {
        match pointing {
            Pointing::Entered => state.hovered = true,
            Pointing::Left => state.hovered = false,
            Pointing::Down { at, button: MouseButton::Main, .. } => {
                state.dragging = true;
                let picked = self.colour_at(at, input.laid());
                input.raise(picked.raise(self.change));
            }
            Pointing::Moved { at } if state.dragging => {
                let picked = self.colour_at(at, input.laid());
                input.raise(picked.raise(self.change));
            }
            Pointing::Up { at, button: MouseButton::Main, .. } if state.dragging => {
                state.dragging = false;
                let picked = self.colour_at(at, input.laid());
                input.raise(picked.raise(self.change));
                if let Raises::Event(commit) = &self.commit {
                    input.raise(picked.raise(*commit));
                }
            }
            Pointing::Down { .. } | Pointing::Moved { .. } | Pointing::Up { .. } => {}
        }
    }

    fn key(&self, _: &mut ColorDragging, key: &Key, input: &mut Input<'_, '_>) -> Used {
        let (delta_s, delta_v) = match key.key_code() {
            Some(KeyCode::ArrowLeft) => (-PLANE_KEY_STEP, 0.0),
            Some(KeyCode::ArrowRight) => (PLANE_KEY_STEP, 0.0),
            Some(KeyCode::ArrowUp) => (0.0, PLANE_KEY_STEP),
            Some(KeyCode::ArrowDown) => (0.0, -PLANE_KEY_STEP),
            _ => return Used::Passed,
        };
        let next = hsv_to_colour(Hsva {
            hue: self.hue,
            saturation: (self.saturation + delta_s).clamp(0.0, 1.0),
            value: (self.value + delta_v).clamp(0.0, 1.0),
            alpha: self.alpha,
        });
        input.raise(next.raise(self.change));
        if let Raises::Event(commit) = &self.commit {
            input.raise(next.raise(*commit));
        }

        Used::Used
    }
}

/// Interactive horizontal Hue strip (`0..360°`) raising live `change(Colour)` and release `commit(Colour)`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ColorHueBar<E> {
    pub hue: f32,
    pub saturation: f32,
    pub value: f32,
    pub alpha: f32,
    pub border_colour: Colour,
    pub change: E,
    pub commit: Raises<E>,
}

impl<E: Event> Raising for ColorHueBar<E> {
    type Event = E;
}

impl<E> ColorHueBar<E> {
    /// Maps a widget-local pointer `at` to a new hue and updated [`Colour`].
    fn colour_at(&self, at: Vec2, laid: &Laid) -> Colour {
        let width = laid.content.width().max(1.0);
        let fraction = ((at.x - laid.content.min.x) / width).clamp(0.0, 1.0);
        let hue = (fraction * 360.0).min(359.9);

        hsv_to_colour(Hsva { hue, saturation: self.saturation, value: self.value, alpha: self.alpha })
    }
}

impl<E: Event> Widget for ColorHueBar<E> {
    type State = ColorDragging;

    fn carries_tag(&self) -> bool {
        is_carry_tag::<E>()
    }

    fn arrange(&self) -> Arrange {
        Arrange::Leaf
    }

    fn measure(&self, _: &Style, measuring: &mut Measuring<'_>, offer: Offer) -> Vec2 {
        let scale = measuring.scale();
        let default_width = DEFAULT_PLANE_WIDTH_PIXELS * scale;
        let default_height = DEFAULT_BAR_HEIGHT_PIXELS * scale;

        Vec2::new(measure_axis(offer.width, default_width), measure_axis(offer.height, default_height))
    }

    fn draw(&self, _: &ColorDragging, style: &Style, laid: &Laid, draws: &mut Draws<'_, '_>) {
        let rect = laid.content;
        if rect.width() <= 0.0 || rect.height() <= 0.0 {
            return;
        }
        let step_width = rect.width() / f32::from(HUE_SEGMENTS);
        let mut fills = Vec::with_capacity(usize::from(HUE_SEGMENTS));
        for index in 0..HUE_SEGMENTS {
            let hue = (f32::from(index) + 0.5) * (360.0 / f32::from(HUE_SEGMENTS));
            let x0 = f32::from(index).mul_add(step_width, rect.min.x);
            let x1 = if index + 1 == HUE_SEGMENTS {
                rect.max.x
            } else {
                x0 + step_width
            };
            let colour = hsv_to_colour(Hsva { hue, saturation: 1.0, value: 1.0, alpha: 1.0 });
            let area = Rect2 { min: Vec2::new(x0, rect.min.y), max: Vec2::new(x1, rect.max.y) };
            fills.push(Fill { area, colour });
        }
        paint(draws, fills, laid.clip);
        draw_frame(draws, rect, laid.clip, self.border_colour, 2.0, laid.scale);
        draw_bar_thumb(draws, rect, laid.clip, self.hue.rem_euclid(360.0) / 360.0, laid.scale);
        ring(style, laid, draws);
    }

    fn pointer(&self, state: &ColorDragging) -> Pointer {
        if state.dragging {
            Pointer::Blocks(Cursor::Grabbing)
        } else {
            Pointer::Blocks(Cursor::Grab)
        }
    }

    fn focusable(&self) -> bool {
        true
    }

    fn hears(&self) -> Hears {
        Hears::Keys(BAR_KEYS)
    }

    fn pointed(&self, state: &mut ColorDragging, pointing: Pointing, input: &mut Input<'_, '_>) {
        match pointing {
            Pointing::Entered => state.hovered = true,
            Pointing::Left => state.hovered = false,
            Pointing::Down { at, button: MouseButton::Main, .. } => {
                state.dragging = true;
                let picked = self.colour_at(at, input.laid());
                input.raise(picked.raise(self.change));
            }
            Pointing::Moved { at } if state.dragging => {
                let picked = self.colour_at(at, input.laid());
                input.raise(picked.raise(self.change));
            }
            Pointing::Up { at, button: MouseButton::Main, .. } if state.dragging => {
                state.dragging = false;
                let picked = self.colour_at(at, input.laid());
                input.raise(picked.raise(self.change));
                if let Raises::Event(commit) = &self.commit {
                    input.raise(picked.raise(*commit));
                }
            }
            Pointing::Down { .. } | Pointing::Moved { .. } | Pointing::Up { .. } => {}
        }
    }

    fn key(&self, _: &mut ColorDragging, key: &Key, input: &mut Input<'_, '_>) -> Used {
        let next_hue = match key.key_code() {
            Some(KeyCode::ArrowLeft) => (self.hue - HUE_KEY_STEP_DEGREES).rem_euclid(360.0),
            Some(KeyCode::ArrowRight) => (self.hue + HUE_KEY_STEP_DEGREES).rem_euclid(360.0),
            Some(KeyCode::Home) => 0.0,
            Some(KeyCode::End) => 359.0,
            _ => return Used::Passed,
        };
        let next =
            hsv_to_colour(Hsva { hue: next_hue, saturation: self.saturation, value: self.value, alpha: self.alpha });
        input.raise(next.raise(self.change));
        if let Raises::Event(commit) = &self.commit {
            input.raise(next.raise(*commit));
        }

        Used::Used
    }
}

/// Interactive horizontal Alpha strip (`0..=1`) over a checkerboard raising live `change(Colour)` and release
/// `commit(Colour)`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ColorAlphaBar<E> {
    pub colour: Colour,
    pub checker_light: Colour,
    pub checker_dark: Colour,
    pub border_colour: Colour,
    pub change: E,
    pub commit: Raises<E>,
}

impl<E: Event> Raising for ColorAlphaBar<E> {
    type Event = E;
}

impl<E> ColorAlphaBar<E> {
    /// Maps a widget-local pointer `at` to a new alpha and updated [`Colour`].
    fn colour_at(&self, at: Vec2, laid: &Laid) -> Colour {
        let width = laid.content.width().max(1.0);
        let alpha = ((at.x - laid.content.min.x) / width).clamp(0.0, 1.0);

        Colour { alpha, ..self.colour }
    }
}

impl<E: Event> Widget for ColorAlphaBar<E> {
    type State = ColorDragging;

    fn carries_tag(&self) -> bool {
        is_carry_tag::<E>()
    }

    fn arrange(&self) -> Arrange {
        Arrange::Leaf
    }

    fn measure(&self, _: &Style, measuring: &mut Measuring<'_>, offer: Offer) -> Vec2 {
        let scale = measuring.scale();
        let default_width = DEFAULT_PLANE_WIDTH_PIXELS * scale;
        let default_height = DEFAULT_BAR_HEIGHT_PIXELS * scale;

        Vec2::new(measure_axis(offer.width, default_width), measure_axis(offer.height, default_height))
    }

    fn draw(&self, _: &ColorDragging, style: &Style, laid: &Laid, draws: &mut Draws<'_, '_>) {
        let rect = laid.content;
        if rect.width() <= 0.0 || rect.height() <= 0.0 {
            return;
        }
        paint_checkerboard(draws, rect, laid.clip, laid.scale, self.checker_light, self.checker_dark);
        let step_width = rect.width() / f32::from(ALPHA_SEGMENTS);
        let mut fills = Vec::with_capacity(usize::from(ALPHA_SEGMENTS));
        for index in 0..ALPHA_SEGMENTS {
            let alpha = (f32::from(index) + 0.5) / f32::from(ALPHA_SEGMENTS);
            let x0 = f32::from(index).mul_add(step_width, rect.min.x);
            let x1 = if index + 1 == ALPHA_SEGMENTS {
                rect.max.x
            } else {
                x0 + step_width
            };
            let colour = Colour { alpha, ..self.colour };
            let area = Rect2 { min: Vec2::new(x0, rect.min.y), max: Vec2::new(x1, rect.max.y) };
            fills.push(Fill { area, colour });
        }
        paint(draws, fills, laid.clip);
        draw_frame(draws, rect, laid.clip, self.border_colour, 2.0, laid.scale);
        draw_bar_thumb(draws, rect, laid.clip, self.colour.alpha, laid.scale);
        ring(style, laid, draws);
    }

    fn pointer(&self, state: &ColorDragging) -> Pointer {
        if state.dragging {
            Pointer::Blocks(Cursor::Grabbing)
        } else {
            Pointer::Blocks(Cursor::Grab)
        }
    }

    fn focusable(&self) -> bool {
        true
    }

    fn hears(&self) -> Hears {
        Hears::Keys(BAR_KEYS)
    }

    fn pointed(&self, state: &mut ColorDragging, pointing: Pointing, input: &mut Input<'_, '_>) {
        match pointing {
            Pointing::Entered => state.hovered = true,
            Pointing::Left => state.hovered = false,
            Pointing::Down { at, button: MouseButton::Main, .. } => {
                state.dragging = true;
                let picked = self.colour_at(at, input.laid());
                input.raise(picked.raise(self.change));
            }
            Pointing::Moved { at } if state.dragging => {
                let picked = self.colour_at(at, input.laid());
                input.raise(picked.raise(self.change));
            }
            Pointing::Up { at, button: MouseButton::Main, .. } if state.dragging => {
                state.dragging = false;
                let picked = self.colour_at(at, input.laid());
                input.raise(picked.raise(self.change));
                if let Raises::Event(commit) = &self.commit {
                    input.raise(picked.raise(*commit));
                }
            }
            Pointing::Down { .. } | Pointing::Moved { .. } | Pointing::Up { .. } => {}
        }
    }

    fn key(&self, _: &mut ColorDragging, key: &Key, input: &mut Input<'_, '_>) -> Used {
        let next_alpha = match key.key_code() {
            Some(KeyCode::ArrowLeft) => (self.colour.alpha - ALPHA_KEY_STEP).clamp(0.0, 1.0),
            Some(KeyCode::ArrowRight) => (self.colour.alpha + ALPHA_KEY_STEP).clamp(0.0, 1.0),
            Some(KeyCode::Home) => 0.0,
            Some(KeyCode::End) => 1.0,
            _ => return Used::Passed,
        };
        let next = Colour { alpha: next_alpha, ..self.colour };
        input.raise(next.raise(self.change));
        if let Raises::Event(commit) = &self.commit {
            input.raise(next.raise(*commit));
        }

        Used::Used
    }
}

/// Optional screen-side state helper pairing a picked [`Colour`] with its in-progress hex draft string.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "lattice.color_picker_state")]
pub struct ColorPickerState {
    pub colour: Colour,
    pub hex_draft: Str,
}

impl Default for ColorPickerState {
    fn default() -> Self {
        Self::new(Colour::WHITE)
    }
}

impl ColorPickerState {
    /// Initializes picker state at `colour` with no pending hex draft.
    #[must_use]
    pub const fn new(colour: Colour) -> Self {
        Self { colour, hex_draft: Str::from_static("") }
    }

    /// Updates `colour` from a plane/bar/preset pick and clears any stale hex draft.
    pub fn set_colour(&mut self, colour: Colour) {
        self.colour = colour;
        self.hex_draft = Str::from_static("");
    }

    /// Applies an edit from the hex `TextInput`, updating `colour` whenever the draft parses cleanly.
    pub fn apply_hex(&mut self, draft: String, show_alpha: bool) -> Option<Colour> {
        self.hex_draft = Str::from_owned(draft);
        let parsed = parse_hex_colour(&self.hex_draft)?;
        let final_colour = if show_alpha {
            parsed
        } else {
            Colour { alpha: 1.0, ..parsed }
        };
        self.colour = final_colour;

        Some(final_colour)
    }
}

/// Keyed preset swatch row entry for [`ColorPicker`].
#[derive(Debug, Clone, Copy, PartialEq)]
struct PresetSwatch {
    index: u32,
    colour: Colour,
}

/// Ordered list of preset swatch colours rendered below [`ColorPicker`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ColorPresets(pub Vec<Colour>);

impl FromIterator<Colour> for ColorPresets {
    fn from_iter<Items: IntoIterator<Item = Colour>>(items: Items) -> Self {
        Self(items.into_iter().collect())
    }
}

impl ColorPresets {
    /// Whether no preset swatches are configured.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Maps preset colours to keyed items for markup rendering.
    fn items(&self) -> Vec<PresetSwatch> {
        (0..).zip(self.0.iter().copied()).map(|(index, colour)| PresetSwatch { index, colour }).collect()
    }
}

/// Markup-safe associated helpers for [`ColorPicker`] and [`ColorSwatchPicker`].
struct PickerHelp;

impl PickerHelp {
    /// Hue component in degrees extracted from `colour`.
    fn hue(colour: Colour) -> f32 {
        colour_to_hsv(colour).hue
    }

    /// Saturation component extracted from `colour`.
    fn saturation(colour: Colour) -> f32 {
        colour_to_hsv(colour).saturation
    }

    /// Value component extracted from `colour`.
    fn value(colour: Colour) -> f32 {
        colour_to_hsv(colour).value
    }

    /// Resolves the text shown in the hex input: caller `hex_draft` when non-empty, otherwise formatted `colour`.
    #[allow(clippy::needless_pass_by_value, reason = "called from widget! markup which passes path values by move")]
    fn hex_string(colour: Colour, hex_draft: Str, show_alpha: bool) -> String {
        if hex_draft.is_empty() {
            format_hex_colour(colour, show_alpha).as_str().to_owned()
        } else {
            hex_draft.as_str().to_owned()
        }
    }

    /// Formats `colour` as uppercase hex for display labels.
    fn hex_label(colour: Colour, show_alpha: bool) -> Str {
        format_hex_colour(colour, show_alpha)
    }

    /// Placeholder string matching the active hex format (`#RRGGBBAA` or `#RRGGBB`).
    const fn placeholder(show_alpha: bool) -> Str {
        if show_alpha {
            Str::from_static("#RRGGBBAA")
        } else {
            Str::from_static("#RRGGBB")
        }
    }

    /// Formats compact RGB (and optional alpha percentage) readout for `colour`.
    fn rgb_readout(colour: Colour, show_alpha: bool) -> Str {
        let [red, green, blue, alpha] = colour_to_srgb_bytes(colour);
        if show_alpha {
            let percent = (u32::from(alpha) * 100 + 127) / 255;
            text!("RGB {red} {green} {blue}  A {percent}%")
        } else {
            text!("RGB {red} {green} {blue}")
        }
    }
}

aethereal_ui::style! {
    picker_shell(p: &Palette): surfaced(p, Surface::Raised, Ink::Divider) {
        width: Length::Pixels(248.0),
        radius: RADIUS_CONTROL_PIXELS,
        padding: Spacing::Md.pad_all(),
        gap: Spacing::Sm.gap_rows(),
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }
    picker_plane {
        width: Length::Share(1.0),
        height: Length::Pixels(DEFAULT_PLANE_HEIGHT_PIXELS),
        shrink: 0.0,
    }
    picker_bar {
        width: Length::Share(1.0),
        height: Length::Pixels(DEFAULT_BAR_HEIGHT_PIXELS),
        shrink: 0.0,
    }
    picker_readout_row {
        width: Length::Share(1.0),
        gap: Spacing::Sm.gap_columns(),
        align_items: Alignment::Center,
        shrink: 0.0,
    }
    picker_hex_field(p: &Palette): surfaced(p, Surface::Inset, Ink::Divider) {
        grow: 1.0,
        min_width: Length::Pixels(96.0),
        min_height: Length::Pixels(26.0),
        radius: 4.0,
        padding: pad(6.0, 6.0, 4.0, 4.0),
        colour: p.ink(Ink::Text),
    }
    picker_presets_row {
        width: Length::Share(1.0),
        gap: gap(6.0, 6.0),
        align_items: Alignment::Center,
        wrap: true,
        shrink: 0.0,
    }
    picker_preset_button(p: &Palette): button(p, Tone::Ghost) {
        width: Length::Pixels(24.0),
        height: Length::Pixels(24.0),
        padding: pad(2.0, 2.0, 2.0, 2.0),
        radius: 4.0,
    }
    picker_preset_swatch {
        width: Length::Pixels(20.0),
        height: Length::Pixels(20.0),
        shrink: 0.0,
    }
    picker_preview_swatch {
        width: Length::Pixels(26.0),
        height: Length::Pixels(26.0),
        shrink: 0.0,
    }
    swatch_trigger(p: &Palette): button(p, Tone::Neutral) {
        gap: Spacing::Sm.gap_columns(),
        padding: pad(6.0, 8.0, 4.0, 4.0),
        min_height: Length::Pixels(28.0),
    }
    swatch_popover(p: &Palette): popover_surface(p) {
        padding: Spacing::Sm.pad_all(),
    }
}

aethereal_ui::widget! {
    /// Interactive studio colour picker combining a 2D saturation-value canvas, hue bar, optional alpha bar, hex
    /// `#RRGGBB`/`#RRGGBBAA` input, compact RGB readout, and optional preset swatch row.
    pub struct ColorPicker {
        palette: Palette,
        colour: Colour = Colour::WHITE,
        hex_draft: Str = Str::from_static(""),
        show_alpha: bool = true,
        presets: ColorPresets = ColorPresets::default(),
    }
    raises change(Colour), commit(Colour), hex_change(String);

    Column { style: picker_shell(&palette),
        ColorPlane {
            style: picker_plane,
            hue: PickerHelp::hue(colour),
            saturation: PickerHelp::saturation(colour),
            value: PickerHelp::value(colour),
            alpha: colour.alpha,
            border_colour: palette.ink(Ink::Divider),
            change => change,
            commit => commit,
        }
        ColorHueBar {
            style: picker_bar,
            hue: PickerHelp::hue(colour),
            saturation: PickerHelp::saturation(colour),
            value: PickerHelp::value(colour),
            alpha: colour.alpha,
            border_colour: palette.ink(Ink::Divider),
            change => change,
            commit => commit,
        }
        ColorAlphaBar {
            show: show_alpha,
            style: picker_bar,
            colour: colour,
            checker_light: palette.surface(Surface::Raised),
            checker_dark: palette.surface(Surface::Deepest),
            border_colour: palette.ink(Ink::Divider),
            change => change,
            commit => commit,
        }
        Row { style: picker_readout_row,
            ColorSwatch { style: picker_preview_swatch, palette: palette, colour: colour, radius: 4.0 }
            TextInput { ..,
                style: picker_hex_field(&palette),
                text: PickerHelp::hex_string(colour, hex_draft, show_alpha),
                placeholder: PickerHelp::placeholder(show_alpha),
                change => hex_change,
            }
        }
        Text { style: mono_small(&palette, Ink::Dim), text: PickerHelp::rgb_readout(colour, show_alpha) }
        Row { show: !presets.is_empty(), style: picker_presets_row, items: presets.items() as preset key preset.index,
            Button { style: picker_preset_button(&palette), click => commit(preset.colour),
                ColorSwatch { style: picker_preset_swatch, palette: palette, colour: preset.colour, radius: 3.0 }
            }
        }
    }
}

aethereal_ui::widget! {
    /// Compact [`ColorSwatch`] trigger button that opens a floating [`ColorPicker`] inside an elevated popover.
    pub struct ColorSwatchPicker {
        palette: Palette,
        colour: Colour = Colour::WHITE,
        hex_draft: Str = Str::from_static(""),
        show_alpha: bool = true,
        presets: ColorPresets = ColorPresets::default(),
    }
    raises change(Colour), commit(Colour), hex_change(String);

    Popup { .., side: Side::Below, modal: false, inside: Inside::Stays,
        Row { style: swatch_trigger(&palette),
            ColorSwatch { style: picker_preset_swatch, palette: palette, colour: colour, radius: 3.0 }
            Text { style: mono_small(&palette, Ink::Text), text: PickerHelp::hex_label(colour, show_alpha) }
        }
        Column { style: swatch_popover(&palette),
            ColorPicker {
                palette: palette,
                colour: colour,
                hex_draft: hex_draft,
                show_alpha: show_alpha,
                presets: presets,
                change => change,
                commit => commit,
                hex_change => hex_change,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ColorPickerState, Hsva, colour_to_hsv, colour_to_srgb_bytes, format_hex_colour, hsv_to_colour, parse_hex_colour,
    };
    use aethereal_render::text::Colour;
    use aethereal_ui::rgba;

    #[test]
    fn hsv_and_colour_round_trip_across_primaries_neutrals_and_alpha() {
        // Catches broken HSV sector selection, missing sRGB/linear transfer curve, or dropped alpha channel.
        let samples = [
            Hsva { hue: 0.0, saturation: 1.0, value: 1.0, alpha: 1.0 },
            Hsva { hue: 60.0, saturation: 0.85, value: 0.9, alpha: 0.75 },
            Hsva { hue: 120.0, saturation: 0.7, value: 0.6, alpha: 1.0 },
            Hsva { hue: 185.0, saturation: 0.55, value: 0.8, alpha: 0.5 },
            Hsva { hue: 240.0, saturation: 1.0, value: 0.95, alpha: 0.25 },
            Hsva { hue: 315.0, saturation: 0.65, value: 0.7, alpha: 1.0 },
        ];
        for expected in samples {
            let colour = hsv_to_colour(expected);
            let actual = colour_to_hsv(colour);
            assert!((actual.hue - expected.hue).abs() < 0.2, "hue mismatch: {actual:?} vs {expected:?}");
            assert!(
                (actual.saturation - expected.saturation).abs() < 1e-3,
                "saturation mismatch: {actual:?} vs {expected:?}"
            );
            assert!((actual.value - expected.value).abs() < 1e-3, "value mismatch: {actual:?} vs {expected:?}");
            assert!((actual.alpha - expected.alpha).abs() < 1e-4, "alpha mismatch: {actual:?} vs {expected:?}");
        }

        let grey = hsv_to_colour(Hsva { hue: 200.0, saturation: 0.0, value: 0.5, alpha: 0.8 });
        let grey_hsv = colour_to_hsv(grey);
        assert!(grey_hsv.saturation.abs() < 1e-4);
        assert!((grey_hsv.value - 0.5).abs() < 1e-3);
        assert!((grey_hsv.alpha - 0.8).abs() < 1e-4);
    }

    #[test]
    fn hex_parse_and_format_round_trip_and_reject_invalid_inputs() {
        // Catches nibble parsing errors, missing alpha channel handling, or panicking on short/garbage strings.
        let teal = parse_hex_colour("#2AD4C2").expect("valid 6-digit hex");
        assert_eq!(colour_to_srgb_bytes(teal), [0x2A, 0xD4, 0xC2, 0xFF]);
        assert_eq!(format_hex_colour(teal, false), "#2AD4C2");
        assert_eq!(format_hex_colour(teal, true), "#2AD4C2FF");

        let translucent = parse_hex_colour("ff880080").expect("valid 8-digit hex without hash");
        assert_eq!(colour_to_srgb_bytes(translucent), [0xFF, 0x88, 0x00, 0x80]);
        assert_eq!(format_hex_colour(translucent, true), "#FF880080");

        let short = parse_hex_colour("#f0a").expect("valid 3-digit shorthand");
        assert_eq!(colour_to_srgb_bytes(short), [0xFF, 0x00, 0xAA, 0xFF]);

        let short_alpha = parse_hex_colour("#0f8c").expect("valid 4-digit shorthand");
        assert_eq!(colour_to_srgb_bytes(short_alpha), [0x00, 0xFF, 0x88, 0xCC]);

        assert_eq!(parse_hex_colour(""), None);
        assert_eq!(parse_hex_colour("#12345"), None);
        assert_eq!(parse_hex_colour("#GGGGGG"), None);
        assert_eq!(parse_hex_colour("#123456789"), None);
    }

    #[test]
    fn picker_state_preserves_partial_hex_draft_until_valid_and_clears_on_pick() {
        // Catches partial hex edits clobbering colour or failing to apply once complete.
        let start = rgba(32, 64, 128, 255);
        let mut state = ColorPickerState::new(start);

        assert_eq!(state.apply_hex(String::from("#FF880"), true), None);
        assert_eq!(state.colour, start);
        assert_eq!(state.hex_draft, "#FF880");

        let applied = state.apply_hex(String::from("#FF8800"), false).expect("valid hex updates state");
        assert_eq!(colour_to_srgb_bytes(applied), [0xFF, 0x88, 0x00, 0xFF]);

        state.set_colour(Colour::WHITE);
        assert!(state.hex_draft.is_empty());
    }
}
