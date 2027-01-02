//! `ScrubField`: compact numeric scrubber and inline editor (ADR-0056: Stock widgets).
//!
//! Pressing and dragging horizontally past [`DRAG_THRESHOLD`] scrubs `value` by `delta_x * step` clamped to `[min,
//! max]`: holding `Shift` applies `0.1×` fine precision and holding `Control` or `Command` snaps to multiples of
//! `step * 10.0`, raising `change` live while dragging and `commit` once on pointer release. Clicking without dragging
//! enters inline typing mode with the full value selected (`Enter` or blur commits valid edits, `Escape` cancels back
//! to the pre-edit value, `Tab` commits and passes focus onward). Double-clicking when `reset_value` is set resets
//! immediately and emits `change` and `commit`. With focus, arrow keys step the value (`Shift` for `0.1×`) and `Enter`
//! begins inline typing.
//!
//! What is typed inline is a [`TextInput`]'s, laid in the value's place and keeping its [`Editing`] here: its moves,
//! deletes, selection, clipboard, history, and composing text are the text input's own, and the field adds only which
//! characters a number takes and how the typing ends.

use super::press::{Press, drop_ring, ring, shade};
use super::text_input::{Editing, TextInput};
use crate::DRAG_THRESHOLD;
use crate::fonts::Measuring;
use crate::input::{
    DefaultWith, Event, Hears, Input, Key, KeyCode, Pointing, Raised, Raises, Raising, Used, is_carry_tag,
};
use crate::style::Style;
use crate::widget::{Arrange, Draws, Laid, Offer, Offered, Quad, Sample, TextDraw, Widget};
use aethereal_data::{Plain, Str};
use aethereal_math::{Rect2, Vec2};
use aethereal_render::draw_list::Pointer;
use aethereal_render::text::{Align, Colour, Font, Outline, Run, Wrap};
use aethereal_window::{Button, Cursor};
use core::mem;

/// Default scrubber width in ems when layout offers no explicit width.
const WIDTH_EMS: f32 = 6.5;

/// Default step increment when the caller leaves `step` unset or non-positive.
const DEFAULT_STEP: f32 = 0.1;

/// Fine-precision drag and keyboard multiplier while `Shift` is held.
const FINE_MULTIPLIER: f32 = 0.1;

/// Coarse snap multiplier when `Control` or `Command` is held.
const SNAP_MULTIPLIER: f32 = 10.0;

/// Maximum decimal precision rendered by `ScrubField`.
const MAX_PRECISION: u8 = 6;

/// Horizontal spacing between prefix badge and value text in logical pixels.
const PREFIX_GAP_PIXELS: f32 = 6.0;

/// Width of the optional left axis accent pip in logical pixels.
const PIP_WIDTH_PIXELS: f32 = 2.0;

/// Horizontal gap between the left axis pip and the prefix label in logical pixels.
const PIP_GAP_PIXELS: f32 = 4.0;

/// Height of the subtle bounded-range fill strip along the bottom edge, in logical pixels.
const FILL_BAR_HEIGHT_PIXELS: f32 = 2.0;

/// Alpha multiplier for the bounded-range progress strip.
const FILL_BAR_STRENGTH: f32 = 0.28;

/// Minimum difference required to consider a numeric value changed.
const VALUE_EPSILON: f32 = 1.0e-6;

/// Interactive numeric scrubber with horizontal drag-to-scrub, click-to-type inline editing, double-click reset, and
/// arrow-key stepping.
#[derive(Debug, Clone, PartialEq)]
pub struct ScrubField<E> {
    pub value: f32,
    pub min: f32,
    pub max: f32,
    pub step: f32,
    pub precision: u8,
    pub prefix: Str,
    pub prefix_colour: Option<Colour>,
    pub suffix: Str,
    pub reset_value: Option<f32>,
    pub change: E,
    pub commit: Raises<E>,
    pub disabled: bool,
}

/// Persistent interaction state of a [`ScrubField`].
#[derive(Debug, Clone, PartialEq, Default, Plain)]
#[kind(name = "aether.ui.scrub")]
pub struct Scrubbing {
    pub hovered: bool,
    pub mode: ScrubMode,
}

/// Interaction phase of a [`ScrubField`], avoiding optional-field state traps.
#[derive(Debug, Clone, PartialEq, Default, Plain)]
#[kind(name = "aether.ui.scrub_mode")]
pub enum ScrubMode {
    /// Resting or keyboard-focused, showing the formatted numeric readout.
    #[default]
    Idle,
    /// Main pointer button went down at `press_x_pixels`, awaiting either drag threshold or click release.
    Pressed { press_x_pixels: f32, start_value: f32, last_x_pixels: f32 },
    /// Actively scrubbing horizontally after crossing [`DRAG_THRESHOLD`].
    Scrubbing { last_x_pixels: f32, accumulated: f32, start_value: f32, last_emitted: f32 },
    /// Inline typing active, `editing` a text input's own state with the text typed so far as its last edit.
    Editing { editing: Editing, original_value: f32, just_entered: bool },
}

impl<E> ScrubField<E> {
    /// Creates a scrubber displaying `value` and raising `change` on live edits.
    #[must_use]
    pub const fn new(value: f32, change: E) -> Self {
        Self {
            value,
            min: f32::NEG_INFINITY,
            max: f32::INFINITY,
            step: DEFAULT_STEP,
            precision: 2,
            prefix: Str::empty(),
            prefix_colour: None,
            suffix: Str::empty(),
            reset_value: None,
            change,
            commit: Raises::Nothing,
            disabled: false,
        }
    }

    /// Sets the inclusive `[min, max]` clamp bounds.
    #[must_use]
    pub const fn range(mut self, min: f32, max: f32) -> Self {
        self.min = min;
        self.max = max;
        self
    }

    /// Sets the per-pixel drag and arrow-key increment.
    #[must_use]
    pub const fn step(mut self, step: f32) -> Self {
        self.step = step;
        self
    }

    /// Sets the displayed decimal precision (`0..=6`).
    #[must_use]
    pub const fn precision(mut self, precision: u8) -> Self {
        self.precision = precision;
        self
    }

    /// Sets the optional short prefix label (such as `"X"`, `"Y"`, `"Z"`).
    #[must_use]
    pub fn prefix(mut self, prefix: Str) -> Self {
        self.prefix = prefix;
        self
    }

    /// Sets an optional accent colour for the prefix label and left pip.
    #[must_use]
    pub const fn prefix_colour(mut self, colour: Colour) -> Self {
        self.prefix_colour = Some(colour);
        self
    }

    /// Sets the optional unit suffix (such as `"m"`, `"deg"`, `"BPM"`, `"dB"`).
    #[must_use]
    pub fn suffix(mut self, suffix: Str) -> Self {
        self.suffix = suffix;
        self
    }

    /// Sets the value restored immediately on double-click.
    #[must_use]
    pub const fn reset_value(mut self, value: f32) -> Self {
        self.reset_value = Some(value);
        self
    }

    /// Sets the event raised once when a scrub drag finishes, a text edit commits, or a keyboard/reset step completes.
    #[must_use]
    pub fn commit(mut self, commit: E) -> Self {
        self.commit = Raises::Event(commit);
        self
    }

    /// Sets whether the scrubber is disabled.
    #[must_use]
    pub const fn with_disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    fn ends(&self) -> (f32, f32) {
        (self.min.min(self.max), self.max.max(self.min))
    }

    fn effective_step(&self) -> f32 {
        if self.step.is_finite() && self.step > 0.0 {
            self.step
        } else {
            DEFAULT_STEP
        }
    }

    fn snap_step(&self) -> f32 {
        self.effective_step() * SNAP_MULTIPLIER
    }

    fn clamped(&self, value: f32) -> f32 {
        let (least, most) = self.ends();
        value.clamp(least, most)
    }

    fn bounded_fraction(&self) -> Option<f32> {
        let (least, most) = self.ends();
        if !least.is_finite() || !most.is_finite() || most <= least {
            return None;
        }
        Some(((self.value - least) / (most - least)).clamp(0.0, 1.0))
    }

    fn display_text(&self) -> String {
        let formatted = format_display(self.value, self.precision);
        if self.suffix.is_empty() {
            formatted
        } else {
            format!("{formatted} {}", self.suffix)
        }
    }

    fn draw_fill_bar(&self, state: &Scrubbing, style: &Style, laid: &Laid, draws: &mut Draws<'_, '_>) {
        let show_fill = !self.disabled && !matches!(state.mode, ScrubMode::Editing { .. });
        if !show_fill {
            return;
        }
        let Some(fraction) = self.bounded_fraction() else {
            return;
        };
        let accent = self.prefix_colour.unwrap_or(style.colour);
        let bar_height = (FILL_BAR_HEIGHT_PIXELS * laid.scale).max(1.0);
        let bar_rect = Rect2::from_origin_size(
            Vec2::new(laid.rect.min.x, laid.rect.max.y - bar_height),
            Vec2::new(laid.rect.width() * fraction, bar_height),
        );
        draws.quad(solid_quad(bar_rect, laid.clip, Colour { alpha: accent.alpha * FILL_BAR_STRENGTH, ..accent }, 0.0));
    }

    /// How far into the content box the prefix label starts, past its accent pip.
    fn prefix_inset(&self, scale: f32) -> f32 {
        if self.prefix_colour.is_some() {
            PIP_GAP_PIXELS.mul_add(scale, pip_width(scale))
        } else {
            0.0
        }
    }

    /// The line the value stands on, past the prefix and centred down the content box, its text set in `font` at `em`.
    fn value_line(&self, (font, em): (Font, f32), laid: &Laid, measuring: &mut Measuring<'_>) -> Rect2 {
        let content = laid.content;
        let line = measuring.line(font, em).unwrap_or(em * 1.35);
        let top = content.min.y + ((content.height() - line) * 0.5).max(0.0);
        let mut left = content.min.x;
        if !self.prefix.is_empty() {
            let prefix = [Run::new(self.prefix.clone(), Colour::WHITE)];
            let width = measuring.text(font, em, &prefix, Wrap::None).map_or(em * 0.7, |measured| measured.width);
            left += self.prefix_inset(laid.scale) + PREFIX_GAP_PIXELS.mul_add(laid.scale, width);
        }

        Rect2 { min: Vec2::new(left, top), max: Vec2::new(content.max.x.max(left), top + line) }
    }

    fn draw_prefix(&self, style: &Style, laid: &Laid, (em, value): (f32, Rect2), draws: &mut Draws<'_, '_>) {
        let content = laid.content;
        let scale = laid.scale;
        if self.prefix.is_empty() {
            return;
        }
        if let Some(pip_colour) = self.prefix_colour {
            let pip_width = pip_width(scale);
            let pip_height = (content.height() * 0.65).max(value.height() * 0.7).min(content.height());
            let pip_y = content.min.y + ((content.height() - pip_height) * 0.5).max(0.0);
            let pip_rect = Rect2::from_origin_size(Vec2::new(content.min.x, pip_y), Vec2::new(pip_width, pip_height));
            draws.quad(solid_quad(pip_rect, laid.clip, pip_colour, pip_width * 0.5));
        }
        let prefix_colour = self.prefix_colour.unwrap_or(style.colour);
        draws.text(TextDraw {
            at: Vec2::new(content.min.x + self.prefix_inset(scale), value.min.y),
            clip: content.intersection(laid.clip),
            font: style.font,
            size: em,
            wrap: Wrap::None,
            align: Align::Left,
            outline: Outline::None,
            runs: vec![Run::new(self.prefix.clone(), prefix_colour)],
        });
    }

    fn draw_readout(&self, style: &Style, laid: &Laid, (em, value): (f32, Rect2), draws: &mut Draws<'_, '_>) {
        let value_clip = Rect2 { min: Vec2::new(value.min.x, laid.content.min.y), max: laid.content.max };
        let shown = self.display_text();
        let runs = vec![Run::new(Str::copy_str(&shown), style.colour)];
        let text_width =
            draws.measuring().text(style.font, em, &runs, Wrap::None).map_or(0.0, |measured| measured.width);
        let x = value.min.x + (value.width() - text_width).max(0.0);
        draws.text(TextDraw {
            at: Vec2::new(x, value.min.y),
            clip: value_clip.intersection(laid.clip),
            font: style.font,
            size: em,
            wrap: Wrap::None,
            align: Align::Left,
            outline: Outline::None,
            runs,
        });
    }
}

/// How wide the accent pip is at `scale`, in pixels.
fn pip_width(scale: f32) -> f32 {
    (PIP_WIDTH_PIXELS * scale).max(1.0)
}

const fn solid_quad(rect: Rect2, clip: Rect2, colour: Colour, radius: f32) -> Quad {
    Quad { rect, clip, colour, border_width: 0.0, border_colour: Colour::CLEAR, radius, sample: Sample::Solid }
}

impl<E: Event> DefaultWith<E> for ScrubField<E> {
    fn default_with(event: E) -> Self {
        Self::new(0.0, event)
    }
}

impl<E: Event> Raising for ScrubField<E> {
    type Event = E;
}

impl<E: Event> ScrubField<E> {
    fn emit_change(&self, value: f32, input: &mut Input<'_, '_>) {
        input.raise(Raised::Number(self.change, value));
    }

    fn emit_commit(&self, value: f32, input: &mut Input<'_, '_>) {
        if let Raises::Event(commit) = self.commit {
            input.raise(Raised::Number(commit, value));
        }
    }

    fn emit_step(&self, raw_value: f32, input: &mut Input<'_, '_>) {
        let next = self.clamped(raw_value);
        if (next - self.value).abs() > VALUE_EPSILON {
            self.emit_change(next, input);
            self.emit_commit(next, input);
        }
    }

    /// Begins inline typing with the whole value selected, so what is typed next goes in its place.
    fn enter_editing(&self, mode: &mut ScrubMode, just_entered: bool) {
        let text = format_editable(self.value, self.precision);
        let caret = u32::try_from(text.len()).unwrap_or(u32::MAX);
        let editing = Editing { caret, edited: text, ..Editing::default() };
        *mode = ScrubMode::Editing { editing, original_value: self.value, just_entered };
    }

    /// The text input the value is typed in, standing on `text`.
    fn typing(&self, text: &str) -> TextInput<E> {
        TextInput::new(text, self.change)
    }

    /// Hands the text input the value is typed in to `take`, with its state and input laid in the value's place. What
    /// it raises is dropped: its text stays in its state, and the field raises a number once it is committed.
    fn reach_typing<T>(
        &self,
        editing: &mut Editing,
        input: &mut Input<'_, '_>,
        take: impl FnOnce(&TextInput<E>, &mut Editing, &mut Input<'_, '_>) -> T,
    ) -> T {
        let typing = self.typing(&editing.edited);
        let laid = *input.laid();
        let set = (input.style().font, input.style().font_size * laid.scale);
        let value = self.value_line(set, &laid, input.measuring());

        input.within(value, |input| take(&typing, editing, input))
    }

    fn commit_editing(&self, mode: &mut ScrubMode, input: &mut Input<'_, '_>) {
        let previous = mem::take(mode);
        let ScrubMode::Editing { editing, original_value, .. } = previous else {
            return;
        };
        let Some(parsed) = parse_number(&editing.edited) else {
            return;
        };
        let next = self.clamped(parsed);
        if (next - original_value).abs() > VALUE_EPSILON || (next - self.value).abs() > VALUE_EPSILON {
            self.emit_change(next, input);
            self.emit_commit(next, input);
        }
    }

    fn pointed_down(&self, state: &mut Scrubbing, at: Vec2, presses: u32, input: &mut Input<'_, '_>) {
        if presses >= 2 {
            if let Some(reset) = self.reset_value {
                let reset_allowed = match &state.mode {
                    ScrubMode::Idle | ScrubMode::Pressed { .. } => true,
                    ScrubMode::Editing { just_entered, .. } => *just_entered,
                    ScrubMode::Scrubbing { .. } => false,
                };
                if reset_allowed {
                    state.mode = ScrubMode::Idle;
                    let target = self.clamped(reset);
                    self.emit_change(target, input);
                    self.emit_commit(target, input);
                    return;
                }
            }
        }

        if let ScrubMode::Editing { editing, just_entered, .. } = &mut state.mode {
            *just_entered = false;
            // A number is one word with its sign and its point, so a double click takes the line, where a text input
            // would take the digits on one side of the point.
            let presses = if presses >= 2 {
                3
            } else {
                1
            };
            let pressing = Pointing::Down { at, button: Button::Main, presses };
            self.reach_typing(editing, input, |typing, editing, input| typing.pointed(editing, pressing, input));
            return;
        }

        let logical_x = input.screen_logical(at).x;
        state.mode =
            ScrubMode::Pressed { press_x_pixels: logical_x, start_value: self.value, last_x_pixels: logical_x };
    }

    fn pointed_moved(&self, state: &mut Scrubbing, at: Vec2, input: &mut Input<'_, '_>) {
        let logical_x = input.screen_logical(at).x;
        let held = input.held();
        let fine = if held.shift {
            FINE_MULTIPLIER
        } else {
            1.0
        };
        match &mut state.mode {
            ScrubMode::Pressed { press_x_pixels, start_value, .. } => {
                let total_delta = logical_x - *press_x_pixels;
                if total_delta.abs() >= DRAG_THRESHOLD {
                    let start = *start_value;
                    let accumulated = self.clamped(total_delta.mul_add(self.effective_step() * fine, start));
                    let next = if held.command() {
                        self.clamped(snap_to(accumulated, self.snap_step()))
                    } else {
                        accumulated
                    };
                    if (next - start).abs() > VALUE_EPSILON {
                        self.emit_change(next, input);
                    }
                    state.mode = ScrubMode::Scrubbing {
                        last_x_pixels: logical_x,
                        accumulated,
                        start_value: start,
                        last_emitted: next,
                    };
                }
            }
            ScrubMode::Scrubbing { last_x_pixels, accumulated, last_emitted, .. } => {
                let delta_x = logical_x - *last_x_pixels;
                *last_x_pixels = logical_x;
                *accumulated = self.clamped(delta_x.mul_add(self.effective_step() * fine, *accumulated));
                let next = if held.command() {
                    self.clamped(snap_to(*accumulated, self.snap_step()))
                } else {
                    *accumulated
                };
                if (next - *last_emitted).abs() > VALUE_EPSILON {
                    *last_emitted = next;
                    self.emit_change(next, input);
                }
            }
            ScrubMode::Editing { editing, .. } => {
                let moving = Pointing::Moved { at };
                self.reach_typing(editing, input, |typing, editing, input| typing.pointed(editing, moving, input));
            }
            ScrubMode::Idle => {}
        }
    }

    fn key_idle(&self, mode: &mut ScrubMode, key: &Key, input: &mut Input<'_, '_>) -> Used {
        let held = key.held;
        let multiplier = if held.shift {
            FINE_MULTIPLIER
        } else if held.command() {
            SNAP_MULTIPLIER
        } else {
            1.0
        };
        let stride = self.effective_step() * multiplier;
        match key.key_code() {
            Some(KeyCode::ArrowLeft | KeyCode::ArrowDown) => {
                self.emit_step(self.value - stride, input);
                Used::Used
            }
            Some(KeyCode::ArrowRight | KeyCode::ArrowUp) => {
                self.emit_step(self.value + stride, input);
                Used::Used
            }
            Some(KeyCode::Enter | KeyCode::NumpadEnter) => {
                self.enter_editing(mode, false);
                Used::Used
            }
            Some(KeyCode::Backspace | KeyCode::Delete) => {
                self.enter_editing(mode, false);
                self.key_editing(mode, key, input)
            }
            _ if key.types() && key.key.chars().all(is_numeric_char) => {
                self.enter_editing(mode, false);
                Used::Used
            }
            _ => Used::Passed,
        }
    }

    fn key_editing(&self, mode: &mut ScrubMode, key: &Key, input: &mut Input<'_, '_>) -> Used {
        let ScrubMode::Editing { editing, just_entered, .. } = mode else {
            return Used::Passed;
        };
        *just_entered = false;
        match key.key_code() {
            Some(KeyCode::Enter | KeyCode::NumpadEnter) => {
                self.commit_editing(mode, input);
                Used::Used
            }
            Some(KeyCode::Escape) => {
                *mode = ScrubMode::Idle;
                Used::Used
            }
            Some(KeyCode::Tab) => {
                self.commit_editing(mode, input);
                Used::Passed
            }
            _ => self.reach_typing(editing, input, |typing, editing, input| typing.key(editing, key, input)),
        }
    }
}

impl<E: Event> Widget for ScrubField<E> {
    type State = Scrubbing;

    fn carries_tag(&self) -> bool {
        is_carry_tag::<E>()
    }

    fn arrange(&self) -> Arrange {
        Arrange::Leaf
    }

    fn measure(&self, style: &Style, measuring: &mut Measuring<'_>, offer: Offer) -> Vec2 {
        let em = style.font_size * measuring.scale();
        let line = measuring.line(style.font, em).unwrap_or(em * 1.35);
        let width = match offer.width {
            Offered::Exactly(width) | Offered::AtMost(width) => width,
            Offered::MinContent | Offered::MaxContent => em * WIDTH_EMS,
        };
        Vec2::new(width, line)
    }

    fn least(&self, style: &Style, measuring: &mut Measuring<'_>) -> Vec2 {
        let em = style.font_size * measuring.scale();
        let line = measuring.line(style.font, em).unwrap_or(em * 1.35);
        Vec2::new(em * 3.0, line)
    }

    fn draw(&self, state: &Scrubbing, style: &Style, laid: &Laid, draws: &mut Draws<'_, '_>) {
        let em = style.font_size * laid.scale;
        let value = self.value_line((style.font, em), laid, draws.measuring());

        self.draw_fill_bar(state, style, laid, draws);
        self.draw_prefix(style, laid, (em, value), draws);
        match &state.mode {
            ScrubMode::Editing { editing, .. } => {
                let within = Laid { content: value, ..*laid };
                self.typing(&editing.edited).draw(editing, style, &within, draws);
            }
            ScrubMode::Idle | ScrubMode::Pressed { .. } | ScrubMode::Scrubbing { .. } => {
                self.draw_readout(style, laid, (em, value), draws);
            }
        }

        if self.disabled {
            drop_ring(style, laid, draws);
        } else if matches!(state.mode, ScrubMode::Editing { .. }) {
            ring(style, laid, draws);
        } else {
            let press = Press {
                hovered: state.hovered,
                pressed: matches!(state.mode, ScrubMode::Pressed { .. } | ScrubMode::Scrubbing { .. }),
            };
            shade(press, style, laid, draws);
        }
    }

    fn pointer(&self, state: &Scrubbing) -> Pointer {
        if self.disabled {
            return Pointer::Blocks(Cursor::Default);
        }
        let cursor = match state.mode {
            ScrubMode::Editing { .. } => Cursor::Text,
            ScrubMode::Idle | ScrubMode::Pressed { .. } | ScrubMode::Scrubbing { .. } => Cursor::EwResize,
        };
        Pointer::Blocks(cursor)
    }

    fn focusable(&self) -> bool {
        !self.disabled
    }

    fn hears(&self) -> Hears {
        if self.disabled {
            Hears::Keys(&[])
        } else {
            Hears::Typing
        }
    }

    fn disabled(&self) -> bool {
        self.disabled
    }

    fn pointed(&self, state: &mut Scrubbing, pointing: Pointing, input: &mut Input<'_, '_>) {
        if self.disabled {
            *state = Scrubbing::default();
            return;
        }
        match pointing {
            Pointing::Entered => state.hovered = true,
            Pointing::Left => state.hovered = false,
            Pointing::Down { at, button: Button::Main, presses } => self.pointed_down(state, at, presses, input),
            Pointing::Moved { at } => self.pointed_moved(state, at, input),
            Pointing::Up { button: Button::Main, over, .. } => match &mut state.mode {
                ScrubMode::Pressed { .. } => {
                    state.mode = ScrubMode::Idle;
                    if over {
                        self.enter_editing(&mut state.mode, true);
                    }
                }
                ScrubMode::Scrubbing { last_emitted, .. } => {
                    self.emit_commit(*last_emitted, input);
                    state.mode = ScrubMode::Idle;
                }
                ScrubMode::Editing { editing, .. } => {
                    self.reach_typing(editing, input, |typing, editing, input| {
                        typing.pointed(editing, pointing, input)
                    });
                }
                ScrubMode::Idle => {}
            },
            Pointing::Down { .. } | Pointing::Up { .. } => {}
        }
    }

    fn key(&self, state: &mut Scrubbing, key: &Key, input: &mut Input<'_, '_>) -> Used {
        if self.disabled {
            return Used::Passed;
        }
        match state.mode {
            ScrubMode::Idle => self.key_idle(&mut state.mode, key, input),
            ScrubMode::Pressed { .. } | ScrubMode::Scrubbing { .. } => {
                if matches!(key.key_code(), Some(KeyCode::Escape)) {
                    if let ScrubMode::Scrubbing { start_value, last_emitted, .. } = state.mode {
                        if (last_emitted - start_value).abs() > VALUE_EPSILON {
                            self.emit_change(start_value, input);
                        }
                    }
                    state.mode = ScrubMode::Idle;
                    return Used::Used;
                }
                Used::Passed
            }
            ScrubMode::Editing { .. } => self.key_editing(&mut state.mode, key, input),
        }
    }

    fn typed(&self, state: &mut Scrubbing, chars: &str, input: &mut Input<'_, '_>) {
        if self.disabled {
            return;
        }
        let filtered: String = chars.chars().filter(|character| is_numeric_char(*character)).collect();
        if filtered.is_empty() && !chars.is_empty() {
            return;
        }
        if matches!(state.mode, ScrubMode::Idle) && !filtered.is_empty() {
            self.enter_editing(&mut state.mode, false);
        }
        if let ScrubMode::Editing { editing, just_entered, .. } = &mut state.mode {
            *just_entered = false;
            self.reach_typing(editing, input, |typing, editing, input| typing.typed(editing, &filtered, input));
        }
    }

    fn composing(&self, state: &mut Scrubbing, text: &str, caret: u32, input: &mut Input<'_, '_>) {
        if self.disabled {
            return;
        }
        if matches!(state.mode, ScrubMode::Idle) && !text.is_empty() {
            self.enter_editing(&mut state.mode, false);
        }
        if let ScrubMode::Editing { editing, just_entered, .. } = &mut state.mode {
            *just_entered = false;
            self.reach_typing(editing, input, |typing, editing, input| typing.composing(editing, text, caret, input));
        }
    }

    fn blurred(&self, state: &mut Scrubbing, input: &mut Input<'_, '_>) {
        if self.disabled {
            *state = Scrubbing::default();
            return;
        }
        match state.mode {
            ScrubMode::Editing { .. } => self.commit_editing(&mut state.mode, input),
            ScrubMode::Pressed { .. } | ScrubMode::Scrubbing { .. } => state.mode = ScrubMode::Idle,
            ScrubMode::Idle => {}
        }
    }
}

/// Whether `character` is valid inside a numeric literal being typed into a [`ScrubField`].
const fn is_numeric_char(character: char) -> bool {
    character.is_ascii_digit() || matches!(character, '.' | '-' | '+' | 'e' | 'E')
}

/// Snaps `value` to the nearest integer multiple of `quantum`.
fn snap_to(value: f32, quantum: f32) -> f32 {
    if !quantum.is_finite() || quantum <= 0.0 {
        return value;
    }
    (value / quantum).round() * quantum
}

/// Formats `value` with fixed decimal precision `precision` (normalizing `-0.0` to `0.0`).
fn format_display(value: f32, precision: u8) -> String {
    let clamped_precision = precision.min(MAX_PRECISION);
    let places = usize::from(clamped_precision);
    let zero_floor = 0.5 * 10.0_f32.powi(-i32::from(clamped_precision));
    let clean = if !value.is_finite() || value.abs() < zero_floor {
        0.0
    } else {
        value
    };
    format!("{clean:.places$}")
}

/// Formats `value` for inline editing, trimming redundant trailing fractional zeros.
fn format_editable(value: f32, precision: u8) -> String {
    let displayed = format_display(value, precision);
    if !displayed.contains('.') {
        return displayed;
    }
    let trimmed = displayed.trim_end_matches('0').trim_end_matches('.');
    String::from(trimmed)
}

/// Parses a user-entered finite floating-point number.
fn parse_number(raw: &str) -> Option<f32> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let parsed = trimmed.parse::<f32>().ok()?;
    parsed.is_finite().then_some(parsed)
}

#[cfg(test)]
mod tests {
    use super::{ScrubField, ScrubMode, Scrubbing, format_display, format_editable};
    use crate::fonts::{Fonts, Texts};
    use crate::input::{Held, Input, Key, Pointing, Raised, Used};
    use crate::style::Style;
    use crate::widget::{Draws, Focused, Laid, Lit, Piece, Span, Widget};
    use aethereal_data::{Str, text};
    use aethereal_math::{Rect2, Vec2};
    use aethereal_render::draw_list::Pointer;
    use aethereal_render::font::Font as FontFile;
    use aethereal_render::text::{Colour, Face, Font, Run, Wrap};
    use aethereal_window::{Button, Cursor};

    /// The renderer's own monospace font, so each character is as wide as the next.
    const MONO: &[u8] = include_bytes!("../../../aethereal-render/fonts/IBMPlexMono-Regular.ttf");

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Ev {
        Change,
        Commit,
    }

    fn fonts() -> Fonts {
        let Ok(font) = FontFile::read(MONO) else {
            panic!("the renderer's monospace font reads");
        };
        let mut fonts = Fonts::default();
        fonts.read(Face::regular(Font::Mono), font.metrics().clone(), Vec::new());

        fonts
    }

    fn style() -> Style {
        Style { font: Font::Mono, font_size: 15.0, ..Style::default() }
    }

    fn laid() -> Laid {
        let rect = Rect2::from_origin_size(Vec2::new(20.0, 10.0), Vec2::new(120.0, 26.0));
        Laid { rect, content: rect, clip: rect, extent: rect.size(), bar: Span::WHOLE, scale: 1.0 }
    }

    fn run_point(field: &ScrubField<Ev>, state: &mut Scrubbing, pointing: Pointing, held: Held) -> Vec<Raised<Ev>> {
        let fonts = fonts();
        let mut texts = Texts::default();
        let mut measuring = fonts.measuring(&mut texts, 1.0);
        let style = style();
        let mut raised = Vec::new();
        let mut clips = Vec::new();
        let mut selecting = Vec::new();
        let mut input =
            Input::new(&style, laid(), &mut measuring, (&mut raised, &mut clips, &mut selecting)).with_held(held);
        field.pointed(state, pointing, &mut input);
        raised.into_iter().filter_map(|item| item.typed::<Ev>().ok()).collect()
    }

    fn run_key(
        field: &ScrubField<Ev>,
        state: &mut Scrubbing,
        code: &str,
        key: &str,
        held: Held,
    ) -> (Used, Vec<Raised<Ev>>) {
        let fonts = fonts();
        let mut texts = Texts::default();
        let mut measuring = fonts.measuring(&mut texts, 1.0);
        let style = style();
        let mut raised = Vec::new();
        let mut clips = Vec::new();
        let mut selecting = Vec::new();
        let mut input =
            Input::new(&style, laid(), &mut measuring, (&mut raised, &mut clips, &mut selecting)).with_held(held);
        let pressed = Key { code: Str::copy_str(code), key: Str::copy_str(key), repeat: false, held };
        let used = field.key(state, &pressed, &mut input);
        let events = raised.into_iter().filter_map(|item| item.typed::<Ev>().ok()).collect();
        (used, events)
    }

    fn run_typed(field: &ScrubField<Ev>, state: &mut Scrubbing, text: &str) {
        let fonts = fonts();
        let mut texts = Texts::default();
        let mut measuring = fonts.measuring(&mut texts, 1.0);
        let style = style();
        let mut raised = Vec::new();
        let mut clips = Vec::new();
        let mut selecting = Vec::new();
        let mut input = Input::new(&style, laid(), &mut measuring, (&mut raised, &mut clips, &mut selecting));
        field.typed(state, text, &mut input);
    }

    fn run_blur(field: &ScrubField<Ev>, state: &mut Scrubbing) -> Vec<Raised<Ev>> {
        let fonts = fonts();
        let mut texts = Texts::default();
        let mut measuring = fonts.measuring(&mut texts, 1.0);
        let style = style();
        let mut raised = Vec::new();
        let mut clips = Vec::new();
        let mut selecting = Vec::new();
        let mut input = Input::new(&style, laid(), &mut measuring, (&mut raised, &mut clips, &mut selecting));
        field.blurred(state, &mut input);
        raised.into_iter().filter_map(|item| item.typed::<Ev>().ok()).collect()
    }

    fn run_composing(field: &ScrubField<Ev>, state: &mut Scrubbing, text: &str) {
        let fonts = fonts();
        let mut texts = Texts::default();
        let mut measuring = fonts.measuring(&mut texts, 1.0);
        let style = style();
        let mut raised = Vec::new();
        let mut clips = Vec::new();
        let mut selecting = Vec::new();
        let mut input = Input::new(&style, laid(), &mut measuring, (&mut raised, &mut clips, &mut selecting));
        field.composing(state, text, 0, &mut input);
    }

    /// Where the `column`th character of the text being typed starts in a field with no prefix, as a pointer meets it.
    fn at_column(column: f32) -> Vec2 {
        let fonts = fonts();
        let mut texts = Texts::default();
        let digit = [Run::new(text!("0"), Colour::WHITE)];
        let Ok(measured) = fonts.measuring(&mut texts, 1.0).text(Font::Mono, 15.0, &digit, Wrap::None) else {
            panic!("a digit is measured");
        };

        Vec2::new(measured.width * column, 13.0)
    }

    /// The text selected of what is typed in `state`, its caret, and the whole of it.
    fn typing(state: &Scrubbing) -> (String, usize, String) {
        let ScrubMode::Editing { editing, .. } = &state.mode else {
            panic!("the field is typed in: {state:?}");
        };
        let (caret, anchor) = (usize::try_from(editing.caret), usize::try_from(editing.anchor));
        let (Ok(caret), Ok(anchor)) = (caret, anchor) else {
            panic!("the caret stands in the text: {state:?}");
        };
        let selected = &editing.edited[caret.min(anchor)..caret.max(anchor)];

        (String::from(selected), caret, editing.edited.clone())
    }

    #[test]
    fn a_press_while_typing_puts_the_caret_there_and_a_drag_selects() {
        // Catches a press in the number's digits sending the caret to its end, a drag across them selecting nothing,
        // and a place measured from the field's edge rather than the value's.
        let pressed = |at| Pointing::Down { at, button: Button::Main, presses: 1 };
        let released = |at| Pointing::Up { at, button: Button::Main, over: true };
        let field = ScrubField::new(12.5, Ev::Change);
        let mut state = Scrubbing::default();
        let _ = run_key(&field, &mut state, "Enter", "Enter", Held::default());

        let _ = run_point(&field, &mut state, pressed(at_column(2.0)), Held::default());
        assert_eq!(typing(&state), (String::new(), 2, String::from("12.5")));

        let raised = run_point(&field, &mut state, Pointing::Moved { at: at_column(4.0) }, Held::default());
        let _ = run_point(&field, &mut state, released(at_column(4.0)), Held::default());
        let _ = run_point(&field, &mut state, Pointing::Moved { at: at_column(0.0) }, Held::default());
        assert!(raised.is_empty());
        assert_eq!(typing(&state), (String::from(".5"), 4, String::from("12.5")));

        let twice = Pointing::Down { at: at_column(3.0), button: Button::Main, presses: 2 };
        let _ = run_point(&field, &mut state, twice, Held::default());
        assert_eq!(typing(&state).0, "12.5");

        let prefixed = ScrubField { prefix: text!("X"), ..field };
        let _ = run_point(&prefixed, &mut state, pressed(at_column(2.0)), Held::default());
        assert_eq!(typing(&state).1, 0);
    }

    #[test]
    fn the_keys_of_a_text_input_edit_the_number() {
        // Catches a field with keys of its own again: a word's delete taking one character, and an undo lost.
        let control = Held { control: true, ..Held::default() };
        let field = ScrubField::new(12.75, Ev::Change).commit(Ev::Commit);
        let mut state = Scrubbing::default();
        let _ = run_key(&field, &mut state, "Enter", "Enter", Held::default());
        let _ = run_key(&field, &mut state, "End", "End", Held::default());

        let _ = run_key(&field, &mut state, "Backspace", "Backspace", control);
        assert_eq!(typing(&state).2, "12.");
        let _ = run_key(&field, &mut state, "KeyZ", "z", control);
        assert_eq!(typing(&state).2, "12.75");

        let _ = run_key(&field, &mut state, "Home", "Home", Held::default());
        let _ = run_key(&field, &mut state, "Delete", "Delete", Held::default());
        let (_, raised) = run_key(&field, &mut state, "Enter", "Enter", Held::default());
        assert_eq!(raised, vec![Raised::Number(Ev::Change, 2.75), Raised::Number(Ev::Commit, 2.75)]);
    }

    #[test]
    fn what_an_input_method_composes_shows_in_the_field_and_commits_in_place_of_the_value() {
        // Catches a composition heard and never drawn, and one begun on a resting field lost with no typing begun.
        let field = ScrubField::new(4.0, Ev::Change);
        let mut state = Scrubbing::default();

        run_composing(&field, &mut state, "");
        assert_eq!(state.mode, ScrubMode::Idle);

        run_composing(&field, &mut state, "12");
        assert!(drawn(&field, &state).contains("12"));

        run_composing(&field, &mut state, "");
        run_typed(&field, &mut state, "12");
        assert_eq!(drawn(&field, &state), "12");
    }

    /// The texts `field` draws as `state` stands, one after another.
    fn drawn(field: &ScrubField<Ev>, state: &Scrubbing) -> String {
        let fonts = fonts();
        let mut texts = Texts::default();
        let mut measuring = fonts.measuring(&mut texts, 1.0);
        let mut pieces = Vec::new();
        let mut draws = Draws::new(&mut pieces, &mut measuring, Focused::Visible, Lit::No);
        field.draw(state, &style(), &laid(), &mut draws);
        let runs = pieces.iter().filter_map(|piece| match piece {
            Piece::Text(text) => Some(&text.runs),
            _ => None,
        });

        runs.flatten().map(|run| run.text.as_str()).collect()
    }

    #[test]
    fn horizontal_drag_scrubs_with_shift_fine_and_command_snap_and_commits_once_on_release() {
        // Catches drag threshold regressions, Shift fine scaling (0.1x), Ctrl/Cmd snapping, and duplicate commit events.
        let field = ScrubField::new(10.0, Ev::Change).range(0.0, 100.0).step(0.5).commit(Ev::Commit);
        let mut state = Scrubbing::default();
        assert_eq!(field.pointer(&state), Pointer::Blocks(Cursor::EwResize));

        let down = run_point(
            &field,
            &mut state,
            Pointing::Down { at: Vec2::new(40.0, 12.0), button: Button::Main, presses: 1 },
            Held::default(),
        );
        assert!(down.is_empty());

        let tiny = run_point(&field, &mut state, Pointing::Moved { at: Vec2::new(42.0, 12.0) }, Held::default());
        assert!(tiny.is_empty());

        let drag = run_point(&field, &mut state, Pointing::Moved { at: Vec2::new(60.0, 12.0) }, Held::default());
        assert_eq!(drag, vec![Raised::Number(Ev::Change, 20.0)]);

        let shift = Held { shift: true, ..Held::default() };
        let fine = run_point(&field, &mut state, Pointing::Moved { at: Vec2::new(70.0, 12.0) }, shift);
        assert_eq!(fine, vec![Raised::Number(Ev::Change, 20.5)]);

        let ctrl = Held { control: true, ..Held::default() };
        let snapped = run_point(&field, &mut state, Pointing::Moved { at: Vec2::new(76.0, 12.0) }, ctrl);
        assert_eq!(snapped, vec![Raised::Number(Ev::Change, 25.0)]);

        let up = run_point(
            &field,
            &mut state,
            Pointing::Up { at: Vec2::new(76.0, 12.0), button: Button::Main, over: true },
            Held::default(),
        );
        assert_eq!(up, vec![Raised::Number(Ev::Commit, 25.0)]);
        assert_eq!(state.mode, ScrubMode::Idle);
    }

    #[test]
    fn click_without_drag_enters_inline_typing_and_enter_escape_blur_behave_cleanly() {
        // Catches click-to-type failing to select all, Enter failing to parse & commit, Escape failing to cancel, or
        // blur dropping valid edits.
        let field = ScrubField::new(4.25, Ev::Change).range(-10.0, 50.0).commit(Ev::Commit);
        let mut state = Scrubbing::default();

        let _ = run_point(
            &field,
            &mut state,
            Pointing::Down { at: Vec2::new(30.0, 12.0), button: Button::Main, presses: 1 },
            Held::default(),
        );
        let _ = run_point(
            &field,
            &mut state,
            Pointing::Up { at: Vec2::new(30.0, 12.0), button: Button::Main, over: true },
            Held::default(),
        );
        assert_eq!(field.pointer(&state), Pointer::Blocks(Cursor::Text));
        assert!(
            matches!(&state.mode, ScrubMode::Editing { editing, .. } if editing.edited == "4.25" && editing.anchor == 0)
        );

        run_typed(&field, &mut state, "12.5");
        let (used, events) = run_key(&field, &mut state, "Enter", "Enter", Held::default());
        assert_eq!(used, Used::Used);
        assert_eq!(events, vec![Raised::Number(Ev::Change, 12.5), Raised::Number(Ev::Commit, 12.5)]);
        assert_eq!(state.mode, ScrubMode::Idle);

        let (used, _) = run_key(&field, &mut state, "Enter", "Enter", Held::default());
        assert_eq!(used, Used::Used);
        run_typed(&field, &mut state, "99");
        let (used, cancelled) = run_key(&field, &mut state, "Escape", "Escape", Held::default());
        assert_eq!(used, Used::Used);
        assert!(cancelled.is_empty());
        assert_eq!(state.mode, ScrubMode::Idle);

        let _ = run_key(&field, &mut state, "Enter", "Enter", Held::default());
        run_typed(&field, &mut state, "75");
        let blurred = run_blur(&field, &mut state);
        assert_eq!(blurred, vec![Raised::Number(Ev::Change, 50.0), Raised::Number(Ev::Commit, 50.0)]);
        assert_eq!(state.mode, ScrubMode::Idle);
    }

    #[test]
    fn double_click_resets_immediately_and_keyboard_arrows_step_with_shift_precision() {
        // Catches click-1 entering Editing blocking click-2 double-click reset, or arrow stepping ignoring Shift.
        let field = ScrubField::new(15.0, Ev::Change).step(1.0).reset_value(0.0).commit(Ev::Commit);
        let mut state = Scrubbing::default();

        let _ = run_point(
            &field,
            &mut state,
            Pointing::Down { at: Vec2::new(30.0, 12.0), button: Button::Main, presses: 1 },
            Held::default(),
        );
        let _ = run_point(
            &field,
            &mut state,
            Pointing::Up { at: Vec2::new(30.0, 12.0), button: Button::Main, over: true },
            Held::default(),
        );
        let reset = run_point(
            &field,
            &mut state,
            Pointing::Down { at: Vec2::new(30.0, 12.0), button: Button::Main, presses: 2 },
            Held::default(),
        );
        assert_eq!(reset, vec![Raised::Number(Ev::Change, 0.0), Raised::Number(Ev::Commit, 0.0)]);
        assert_eq!(state.mode, ScrubMode::Idle);

        let (used, up_step) = run_key(&field, &mut state, "ArrowRight", "ArrowRight", Held::default());
        assert_eq!(used, Used::Used);
        assert_eq!(up_step, vec![Raised::Number(Ev::Change, 16.0), Raised::Number(Ev::Commit, 16.0)]);

        let shift = Held { shift: true, ..Held::default() };
        let (used, fine_step) = run_key(&field, &mut state, "ArrowLeft", "ArrowLeft", shift);
        assert_eq!(used, Used::Used);
        assert_eq!(fine_step, vec![Raised::Number(Ev::Change, 14.9), Raised::Number(Ev::Commit, 14.9)]);
    }

    #[test]
    fn disabled_scrub_field_is_inert_and_normalizes_negative_zero_display() {
        // Catches disabled scrubbers accepting input or formatting -0.00 with a stray minus sign.
        let field = ScrubField::new(5.0, Ev::Change).commit(Ev::Commit).with_disabled(true);
        let mut state = Scrubbing::default();
        assert!(!field.focusable());
        assert!(field.disabled());
        assert_eq!(field.pointer(&state), Pointer::Blocks(Cursor::Default));

        let events = run_point(
            &field,
            &mut state,
            Pointing::Down { at: Vec2::new(10.0, 10.0), button: Button::Main, presses: 2 },
            Held::default(),
        );
        assert!(events.is_empty());
        let (used, key_events) = run_key(&field, &mut state, "ArrowRight", "ArrowRight", Held::default());
        assert_eq!(used, Used::Passed);
        assert!(key_events.is_empty());

        assert_eq!(format_display(-0.0001, 2), "0.00");
        assert_eq!(format_editable(2.50, 2), "2.5");
        assert_eq!(format_editable(3.00, 2), "3");
    }
}
