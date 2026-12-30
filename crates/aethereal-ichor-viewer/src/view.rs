//! [`Viewport`], a part (ADR-0056: Parts): the stage's picture, with the camera's bar over it and playback's beneath.

use crate::camera::CameraPreset;
use crate::canvas::{CanvasEvent, StageCanvas};
use crate::driver::StageCommand;
use crate::playback::{LocomotionMode, MOST_LOCOMOTION_METERS_PER_SECOND, SpeedPreset};
use crate::state::{MOST_WIND_METERS_PER_SECOND, StagePicture, ViewerState};
use aethereal_data::Plain;
use aethereal_ichor_render::StorybookMood;
use aethereal_lattice::controls::{
    Chosen, ChromeButton, Dropdown, NumberField, Options, RuleV, SegmentItem, SegmentItems, SegmentedControl, Tone,
};
use aethereal_lattice::palette::{Ink, Palette, Surface};
use aethereal_lattice::styles::{Spacing, mono_small, row_wrap, surfaced};
use aethereal_ui::prelude::*;

/// The moods offered, in their order, each with its name.
const MOODS: [(StorybookMood, &str); 4] = [
    (StorybookMood::MorningAtelierPaper, "Morning"),
    (StorybookMood::GoldenRembrandt, "Golden"),
    (StorybookMood::MoonlitDream, "Moonlit"),
    (StorybookMood::CandlelitEmber, "Candlelit"),
];

/// No segment's number, for a control of which none is chosen.
const NO_SEGMENT: u32 = u32::MAX;

/// A stage's picture and the controls of it. It hands up each [`StageCommand`] for its holder to send.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "ichor.viewer.viewport")]
pub struct Viewport {
    state: ViewerState,
}

aethereal_ui::style! {
    viewport_root(p: &Palette): surfaced(p, Surface::Deepest, Ink::Divider) {
        width: fill,
        height: fill,
        min_width: px(0.0),
        min_height: px(0.0),
        align_items: Alignment::Stretch,
    }
    bar(p: &Palette): row_wrap {
        width: fill,
        padding: Spacing::pad_xy(Spacing::Sm, Spacing::Xs),
        background: p.surface(Surface::Sheet),
        shrink: 0.0,
    }
    picture {
        width: fill,
        grow: 1.0,
        basis: px(0.0),
        min_height: px(0.0),
    }
    canvas(p: &Palette) {
        width: fill,
        height: fill,
        colour: p.ink(Ink::Divider),
    }
    notice(p: &Palette): mono_small(p, Ink::Dim) {
        align_self: SelfAlign::Own(Alignment::Center),
        justify_self: SelfAlign::Own(Alignment::Center),
    }
    play_slot { width: px(56.0), shrink: 0.0 }
    number_slot { width: px(130.0), shrink: 0.0 }
}

aethereal_ui::part! { Viewport, (palette: Palette) -> StageCommand,
    Column { style: viewport_root(&palette),
        Row { style: bar(&palette),
            SegmentedControl { .., palette: palette, options: Viewport::camera_segments(), selected: self.camera_segment(), choose => self.choose_camera() }
            ChromeButton { palette: palette, tone: Tone::Neutral, click => self.reset_camera(), "Reset" }
            ChromeButton { palette: palette, tone: Tone::selected_if(self.state.turntable_enabled()), click => self.toggle_turntable(), "Turntable" }
            RuleV { palette: palette }
            ChromeButton { palette: palette, tone: Tone::selected_if(self.state.show_ground()), click => self.toggle_ground(), "Ground" }
            Dropdown { palette: palette, options: Viewport::mood_options(), chosen: self.mood_option(), choose => self.choose_mood() }
        }
        Stack { style: picture,
            StageCanvas { style: canvas(&palette), texture: self.state.texture(), steer => self.steer() }
            Text { style: notice(&palette), text: self.notice() }
        }
        Row { style: bar(&palette),
            Row { style: play_slot,
                ChromeButton { palette: palette, tone: Tone::selected_if(self.state.is_paused()), click => self.toggle_pause(), if self.state.is_paused() { "Play" } else { "Pause" } }
            }
            ChromeButton { palette: palette, tone: self.step_tone(), click => self.step(), "Step" }
            SegmentedControl { .., palette: palette, options: Viewport::speed_segments(), selected: self.speed_segment(), choose => self.choose_speed() }
            RuleV { palette: palette }
            SegmentedControl { .., palette: palette, options: Viewport::mode_segments(), selected: self.mode_segment(), choose => self.choose_mode() }
            Row { style: number_slot,
                NumberField {
                    ..,
                    palette: palette,
                    value: self.state.locomotion_speed(),
                    min: 0.0,
                    max: MOST_LOCOMOTION_METERS_PER_SECOND,
                    step: 0.1,
                    precision: 1,
                    prefix: "Speed",
                    suffix: "m/s",
                    change => self.set_speed(),
                }
            }
            Row { style: number_slot,
                NumberField {
                    ..,
                    palette: palette,
                    value: self.state.wind_strength(),
                    min: 0.0,
                    max: MOST_WIND_METERS_PER_SECOND,
                    step: 0.5,
                    precision: 1,
                    prefix: "Wind",
                    suffix: "m/s",
                    change => self.set_wind(),
                }
            }
        }
    }
}

#[aethereal_ui::events]
impl Viewport {
    fn steer(&mut self, event: CanvasEvent) -> StageCommand {
        self.state.on_canvas(event)
    }

    fn choose_camera(&mut self, segment: u32) -> Option<StageCommand> {
        nth(&CameraPreset::ALL, segment).map(|preset| self.state.turn_to(preset))
    }

    fn reset_camera(&mut self) -> StageCommand {
        self.state.reset_camera()
    }

    const fn toggle_turntable(&mut self) {
        self.state.toggle_turntable();
    }

    const fn toggle_ground(&mut self) -> StageCommand {
        self.state.toggle_ground()
    }

    fn choose_mood(&mut self, Chosen(option): Chosen) -> Option<StageCommand> {
        nth(&MOODS, option).map(|(mood, _)| self.state.set_mood(mood))
    }

    const fn toggle_pause(&mut self) -> StageCommand {
        self.state.toggle_pause()
    }

    fn step(&mut self) -> Option<StageCommand> {
        self.state.step()
    }

    fn choose_speed(&mut self, segment: u32) -> Option<StageCommand> {
        nth(&SpeedPreset::ALL, segment).map(|preset| self.state.set_speed(preset))
    }

    fn choose_mode(&mut self, segment: u32) -> Option<StageCommand> {
        nth(&LocomotionMode::ALL, segment).map(|mode| self.state.set_locomotion_speed(mode.meters_per_second()))
    }

    fn set_speed(&mut self, meters_per_second: f32) -> StageCommand {
        self.state.set_locomotion_speed(meters_per_second)
    }

    fn set_wind(&mut self, meters_per_second: f32) -> StageCommand {
        self.state.set_wind_strength(meters_per_second)
    }
}

impl Viewport {
    /// A viewport of what `state` shows.
    #[must_use]
    pub const fn new(state: ViewerState) -> Self {
        Self { state }
    }

    /// What it shows.
    #[must_use]
    pub const fn state(&self) -> &ViewerState {
        &self.state
    }

    /// What it shows, to be changed by more than its controls: a character framed, or an answer taken in.
    pub const fn state_mut(&mut self) -> &mut ViewerState {
        &mut self.state
    }

    /// Goes on by a tick of `delta_nanos`, as [`ViewerState::advance`] says.
    #[must_use]
    pub fn advance(&mut self, delta_nanos: u64) -> Option<StageCommand> {
        self.state.advance(delta_nanos)
    }

    /// Has the stage draw at the size that `screen` laid the canvas out at, if that is another than it was. `at` is
    /// where the viewport's holder placed it. Asked once a tick, it costs a lookup.
    #[must_use]
    pub fn laid_out(&mut self, screen: &Screen, at: &KeyPath) -> Option<StageCommand> {
        let laid = screen.laid(&canvas_at(at))?;
        let event = CanvasEvent::resized(&laid, self.state.canvas_size())?;

        Some(self.state.on_canvas(event))
    }

    fn camera_segments() -> SegmentItems {
        segments(CameraPreset::ALL.map(CameraPreset::label))
    }

    fn camera_segment(&self) -> u32 {
        self.state.camera_preset().map_or(NO_SEGMENT, |preset| place(&CameraPreset::ALL, preset))
    }

    fn speed_segments() -> SegmentItems {
        segments(SpeedPreset::ALL.map(SpeedPreset::label))
    }

    fn speed_segment(&self) -> u32 {
        place(&SpeedPreset::ALL, self.state.speed_preset())
    }

    fn mode_segments() -> SegmentItems {
        segments(LocomotionMode::ALL.map(LocomotionMode::label))
    }

    fn mode_segment(&self) -> u32 {
        place(&LocomotionMode::ALL, self.state.locomotion_mode())
    }

    fn mood_options() -> Options {
        MOODS.map(|(_, label)| label).into_iter().collect()
    }

    fn mood_option(&self) -> u32 {
        place(&MOODS.map(|(mood, _)| mood), self.state.mood_preset())
    }

    /// A step is of a paused stage alone, and its button stays where it is.
    const fn step_tone(&self) -> Tone {
        Tone::when(self.state.is_paused(), Tone::Neutral, Tone::Disabled)
    }

    /// What is written where the picture is to be, and nothing over one.
    const fn notice(&self) -> Str {
        match self.state.picture() {
            StagePicture::Waiting => Str::from_static("Waiting for the stage"),
            StagePicture::Live { .. } => Str::empty(),
            StagePicture::Refused => Str::from_static("The stage draws no picture here"),
        }
    }
}

/// Where the [`StageCanvas`] is of a [`Viewport`] placed at `at`: first in the picture, which is second in the column.
#[must_use]
pub fn canvas_at(at: &KeyPath) -> KeyPath {
    at.child(Segment::Place(1)).child(Segment::Place(0))
}

fn segments(labels: impl IntoIterator<Item = &'static str>) -> SegmentItems {
    (0..).zip(labels).map(|(id, label)| SegmentItem::new(id, Str::from_static(label))).collect()
}

fn nth<T: Copy>(all: &[T], place: u32) -> Option<T> {
    usize::try_from(place).ok().and_then(|place| all.get(place)).copied()
}

/// Where `one` is in `all`.
fn place<T: Copy + PartialEq>(all: &[T], one: T) -> u32 {
    (0..).zip(all).find(|(_, other)| **other == one).map_or(NO_SEGMENT, |(place, _)| place)
}
