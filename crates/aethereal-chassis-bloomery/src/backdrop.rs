#![allow(clippy::suboptimal_flops, reason = "procedural wave and dither math prioritizes readability over FMA")]

//! [`VoidBackdrop`]: the back layer pinned on `CorkBoard` (`PinLayer::Back`), filling the window with a soft warm
//! stone-and-washi ground etched in crisp, rolling Ukiyo-e ASCII ocean waves derived from [`Theme::Bloom`].
//!
//! When the workspace is inert (no board screen in focus), the waves read clearly at medium mineral ink; once a
//! workspace screen takes focus, the backdrop steps smoothly out of focus into a whisper-soft ground.

use aethereal_actor::{
    Anywhere, Beginning, Fault, Portability, Portable, TakeOverError, Tick, Turn, Upgrade, Upgrades, actor,
};
use aethereal_data::Bound;
use aethereal_lattice::palette::{Ink, Opacity, Palette, Surface, Theme};
use aethereal_math::Vec2;
use aethereal_render::pass::Interface;
use aethereal_render::text::{Align, Colour, Font, Outline, Run, Wrap};
use aethereal_ui::prelude::*;
use aethereal_ui::{Arrange, Draws, Laid, Measuring, Offer, Offered, Quad, Sample, Stateless, TextDraw, Widget};

/// Monospace ASCII density ramp matching classic woodblock ASCII shading from airy foam to deep wave shadow.
const RAMP: [u8; 8] = *b" .:*IVFN";

/// Fixed logical font size for the background ASCII field: resizing changes character count, never glyph size.
const GLYPH_SIZE: f32 = 11.0;

/// Logical pixel wavelength of the primary ocean swells, keeping wave proportions constant at any window size.
const WAVE_PIXELS: f32 = 220.0;

/// Animation step in nanoseconds (~8 Hz): smooth, unmistakable rolling ocean motion at sub-millisecond GPU cost.
const PHASE_STEP_NANOS: u64 = 125_000_000;

/// Full-window custom widget rendering sculpted, rolling Ukiyo-e ASCII ocean waves over Bloom's warm washi ground.
#[derive(Debug, Clone, Copy, PartialEq)]
struct AsciiWaveField {
    ground: Colour,
    ink: Colour,
    /// Quantized flow phase in radians, advancing smoothly with program time.
    phase: f32,
}

impl AsciiWaveField {
    /// Trochoidal (asymmetric curling) ocean wave profile: sharper crests and broader troughs than a plain sine.
    fn trochoid(x: f32) -> f32 {
        let base = x.sin();

        (x + 0.58 * base).sin()
    }

    /// Computes one layered Ukiyo-e wave band at vertical coordinate `v` (`0` = top, `1` = bottom) given its rolling
    /// `crest_v`, shading `depth`, and horizontal coordinate `wx` / `phase` for woodblock water striations.
    ///
    /// Returns `Some(density)` when `v` lies inside this wave's crest or shadowed body (occluding waves behind it),
    /// or `None` when `v` is open sky above this crest.
    fn wave_band(v: f32, crest_v: f32, depth: f32, wx: f32, phase: f32, strength: f32) -> Option<f32> {
        let dy = v - crest_v;
        if dy < 0.0 {
            return None;
        }
        // Crisp bright breaking-foam lip right along the top of the crest (just like woodblock wave foam).
        if dy < 0.022 {
            let foam_fleck = 0.5 + 0.5 * (wx * 7.5 - phase * 1.4).sin();
            return Some(if foam_fleck > 0.62 {
                0.30
            } else {
                0.04
            });
        }
        // Dark sculpted edge immediately below the foam, tapering into curving woodblock water-rib striations.
        let body = (dy - 0.022) / depth;
        let crest_shadow = (-body * 1.9).exp();
        let ribs = 0.5 + 0.5 * (dy * 72.0 - (wx * 2.2 - phase * 0.5).sin() * 2.4).sin();
        let stripe = 0.38f32.mul_add(ribs, 0.62);
        let density = (strength * crest_shadow * stripe).clamp(0.08, 1.0);

        Some(density)
    }

    /// Computes the ASCII glyph at world-space logical coordinates `(wx, wy)` and normalized height `v` at `phase`.
    ///
    /// Combines slow standing swells (rising and subsiding in place) with opposing gentle cross-currents so localized
    /// wave crests swell, curl, and dissolve organically instead of scrolling sideways like a linear marquee.
    fn glyph_at(wx: f32, wy: f32, v: f32, phase: f32) -> u8 {
        // Opposing slow swells + standing breathing envelopes so wave peaks form and subside organically.
        let swell = |kx: f32, speed_r: f32, speed_l: f32, seed: f32| -> f32 {
            let right = Self::trochoid(wx * kx - phase * speed_r + seed);
            let left = Self::trochoid(wx * (kx * 0.78) + phase * speed_l - seed * 0.6);
            let breathe = 0.55 + 0.45 * (wx * 0.32 + phase * 0.24 + seed).sin();
            (0.62 * right + 0.38 * left) * breathe
        };

        let c4 = 0.84 - 0.072 * swell(1.25, 0.38, 0.27, 0.4) - 0.018 * (wx * 2.4 + phase * 0.52).sin();
        let c3 = 0.69 - 0.090 * swell(0.98, 0.31, 0.22, 2.1) - 0.024 * (wx * 1.9 - phase * 0.44 + 0.8).cos();
        let c2 = 0.54 - 0.098 * swell(0.76, 0.24, 0.19, 4.3) - 0.026 * (wx * 1.5 + phase * 0.35 - 0.9).sin();
        let c1 = 0.39 - 0.076 * swell(0.58, 0.18, 0.14, 1.5) - 0.020 * (wx * 1.2 - phase * 0.28 + 1.4).cos();

        let density = Self::wave_band(v, c4, 0.20, wx, phase, 0.98)
            .or_else(|| Self::wave_band(v, c3, 0.21, wx + 1.3, phase * 0.8, 0.90))
            .or_else(|| Self::wave_band(v, c2, 0.22, wx + 2.7, phase * 0.65, 0.78))
            .or_else(|| Self::wave_band(v, c1, 0.20, wx + 4.1, phase * 0.5, 0.58))
            .unwrap_or_else(|| {
                // Soft sky stipple & distant drifting mist wisps above the waves.
                let cloud = (0.5 + 0.5 * (wx * 0.45 - phase * 0.14 + (wy * 0.9).sin() * 0.8).sin())
                    * (0.5 + 0.5 * (wy * 1.4 + 0.4).cos());
                if cloud > 0.62 {
                    0.20
                } else {
                    0.14
                }
            });

        let level = (density * 7.4).clamp(0.0, 7.0);
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let idx = (level as usize).min(RAMP.len() - 1);

        RAMP[idx]
    }
}

impl Widget for AsciiWaveField {
    type State = Stateless;

    fn arrange(&self) -> Arrange {
        Arrange::Leaf
    }

    fn measure(&self, _: &Style, _: &mut Measuring<'_>, offer: Offer) -> Vec2 {
        let width = match offer.width {
            Offered::Exactly(width) | Offered::AtMost(width) => width.max(0.0),
            Offered::MinContent | Offered::MaxContent => 0.0,
        };
        let height = match offer.height {
            Offered::Exactly(height) | Offered::AtMost(height) => height.max(0.0),
            Offered::MinContent | Offered::MaxContent => 0.0,
        };

        Vec2::new(width, height)
    }

    fn draw(&self, _: &Stateless, _: &Style, laid: &Laid, draws: &mut Draws<'_, '_>) {
        let box_ = laid.content;
        let width = box_.width();
        let height = box_.height();
        if width <= 0.0 || height <= 0.0 {
            return;
        }

        draws.quad(Quad {
            rect: box_,
            clip: laid.clip,
            colour: self.ground,
            border_width: 0.0,
            border_colour: self.ground,
            radius: 0.0,
            sample: Sample::Solid,
        });

        // Fixed logical glyph size (IBM Plex Mono: advance 0.60 em, line height 1.30 em): resizing the window changes
        // character count, never glyph size.
        let size = GLYPH_SIZE * laid.scale;
        let char_w = size * 0.60;
        let line_h = size * 1.30;
        let wave_unit = WAVE_PIXELS * laid.scale;
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let cols = (width / char_w).ceil().clamp(1.0, 1200.0) as usize;
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let rows = (height / line_h).ceil().clamp(1.0, 320.0) as usize;

        // Split into horizontal text bands well under the renderer's 64 KiB per-text run limit.
        let rows_per_band = (48_000 / (cols + 1)).max(1);
        #[allow(clippy::cast_precision_loss)]
        let total_rows = rows.max(1) as f32;

        let mut band_start = 0;
        while band_start < rows {
            let band_end = (band_start + rows_per_band).min(rows);
            let mut art = String::with_capacity((cols + 1) * (band_end - band_start));
            for row in band_start..band_end {
                #[allow(clippy::cast_precision_loss)]
                let row_f = row as f32 + 0.5;
                let v = row_f / total_rows;
                let wy = (row_f * line_h) / wave_unit;
                for col in 0..cols {
                    #[allow(clippy::cast_precision_loss)]
                    let col_f = col as f32 + 0.5;
                    let wx = (col_f * char_w) / wave_unit;
                    art.push(Self::glyph_at(wx, wy, v, self.phase) as char);
                }
                if row + 1 < band_end {
                    art.push('\n');
                }
            }
            #[allow(clippy::cast_precision_loss)]
            let band_y = (band_start as f32).mul_add(line_h, box_.min.y);
            draws.text(TextDraw {
                at: Vec2::new(box_.min.x, band_y),
                clip: laid.clip,
                font: Font::Mono,
                size,
                wrap: Wrap::None,
                align: Align::Left,
                outline: Outline::None,
                runs: vec![Run::new(Str::from_owned(art), self.ink)],
            });
            band_start = band_end;
        }
    }
}

/// Whether the backdrop is in focus (inert lobby, clearly sculpted waves) or defocused behind an active board widget.
#[derive(aethereal_data::Plain, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[kind(name = "aether.bloomery.backdrop_focus")]
pub enum BackdropFocus {
    /// Inert lobby state: waves read clearly as sculpted woodblock ASCII art.
    #[default]
    Clear,
    /// A workspace widget is active on the board: waves recede softly out of focus so they never distract.
    Soft,
}

/// The back-layer screen filling the window with Bloomery's rolling Ukiyo-e ASCII ocean waves.
#[derive(Bound, Portability)]
#[kind(name = "aether.bloomery.void_backdrop")]
pub struct VoidBackdrop {
    pub(crate) ui: Screen,
    palette: Palette,
    focus: BackdropFocus,
    /// Quantized step counter driving the rolling wave phase.
    phase_step: u64,
}

impl VoidBackdrop {
    /// The base sheet colour of its ground.
    #[must_use]
    pub const fn void(&self) -> Colour {
        self.palette.surface(Surface::Sheet)
    }

    /// Ink strength adapts to `focus`: clear mineral graphite while inert, whisper-soft when a board widget is active.
    fn ink(&self) -> Colour {
        let alpha = match self.focus {
            BackdropFocus::Clear => 0.52,
            BackdropFocus::Soft => 0.18,
        };

        self.palette.faded(Ink::Dim, alpha)
    }

    /// Current wave flow phase in radians.
    fn phase(&self) -> f32 {
        #[allow(clippy::cast_precision_loss)]
        let steps = (self.phase_step % 60_000) as f32;

        steps * 0.08
    }
}

#[cfg(all(feature = "bundled", not(target_arch = "wasm32")))]
impl aethereal_ui::DefaultPin for VoidBackdrop {
    const PIN: PinName = PinName::new("void");
    const LAYER: aethereal_ui::PinLayer = aethereal_ui::PinLayer::Back;
    const WASM: &'static [u8] = include_bytes!(env!("AETHEREAL_BLOOMERY_WASM"));
}

aethereal_ui::style! {
    whole { width: Length::Share(1.0), height: Length::Share(1.0) }
}

aethereal_ui::view! { VoidBackdrop, ui,
    AsciiWaveField { style: whole, ground: self.void(), ink: self.ink(), phase: self.phase() }
}

impl Controls for VoidBackdrop {}

#[aethereal_ui::events]
impl VoidBackdrop {}

#[actor(parent = Anywhere, key = u64, with(aethereal_ui::screen))]
impl VoidBackdrop {
    /// Begins its screen in the window's interface pass and subscribes to `Tick` for rolling wave motion.
    fn begin(config: PinConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let target = Target::of::<Interface>(config.frame);
        let ui = Screen::begin(target, config.viewport, turn)?;
        turn.subscribe::<Tick>();

        Ok(Self { ui, palette: Palette::of(Theme::Bloom, Opacity::Solid), focus: BackdropFocus::Clear, phase_step: 0 })
    }

    /// Advances the quantized wave phase only when the next step is reached.
    #[on]
    #[allow(clippy::unnecessary_wraps, reason = "handler returns Result")]
    fn tick(&mut self, tick: Tick) -> Result<(), Fault> {
        let step = tick.elapsed_nanos / PHASE_STEP_NANOS;
        if step != self.phase_step {
            self.phase_step = step;
        }

        Ok(())
    }

    #[tell]
    fn unpin(&mut self, _: Unpin, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.close();

        Ok(())
    }
}

impl Upgrades for VoidBackdrop {
    fn upgrade(&self) -> Upgrade {
        Upgrade::Now
    }

    fn take_over(old: Portable<Self>) -> Result<Self, TakeOverError> {
        let Some(ui) = old.form.ui? else {
            return Err(TakeOverError::missing("ui"));
        };

        Ok(Self {
            ui,
            palette: Palette::of(Theme::Bloom, Opacity::Solid),
            focus: old.form.focus.ok().flatten().unwrap_or_default(),
            phase_step: old.form.phase_step.ok().flatten().unwrap_or(0),
        })
    }
}
