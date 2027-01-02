//! [`Viewport`], a part (ADR-0056: Parts): the stage's picture, with the camera's bar over it and playback's beneath.

use crate::camera::CameraPreset;
use crate::canvas::{CanvasEvent, StageCanvas};
use crate::driver::StageCommand;
use crate::playback::{LocomotionMode, MOST_LOCOMOTION_METERS_PER_SECOND, SpeedPreset};
use crate::state::{AssetStatus, MOST_WIND_METERS_PER_SECOND, StagePicture, ViewerState};
use aethereal_data::Plain;
use aethereal_ichor_render::StorybookMood;
use aethereal_lattice::controls::{
    Chosen, ChromeButton, Dropdown, NumberField, Options, RuleV, SegmentItem, SegmentItems, SegmentedControl, Tone,
};
use aethereal_lattice::palette::{Ink, Palette, Surface};
use aethereal_lattice::styles::{RADIUS_CONTROL_PIXELS, Spacing, body_small, mono_small, row_wrap, surfaced};
use aethereal_math::Vec2;
use aethereal_render::text::Align;
use aethereal_ui::prelude::*;
use aethereal_ui::widgets::Flow;

/// The moods offered, in their order, each with its name.
const MOODS: [(StorybookMood, &str); 4] = [
    (StorybookMood::MorningAtelierPaper, "Morning"),
    (StorybookMood::GoldenRembrandt, "Golden"),
    (StorybookMood::MoonlitDream, "Moonlit"),
    (StorybookMood::CandlelitEmber, "Candlelit"),
];

/// No segment's number, for a control of which none is chosen.
const NO_SEGMENT: u32 = u32::MAX;

/// Widest a status notice over the canvas grows before wrapping, in logical pixels.
pub const MOST_NOTICE_WIDTH_PIXELS: f32 = 360.0;

/// Severity of a viewport status notice, which picks its quiet hairline outline and title ink.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NoticeTone {
    Muted,
    Warn,
    Error,
}

impl NoticeTone {
    const fn border(self) -> Ink {
        match self {
            Self::Muted => Ink::Divider,
            Self::Warn => Ink::Warn,
            Self::Error => Ink::Error,
        }
    }

    const fn title_ink(self) -> Ink {
        match self {
            Self::Muted => Ink::Dim,
            Self::Warn | Self::Error => Ink::Text,
        }
    }
}

/// A status notice shown centered over the canvas while the stage or asset is not ready.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Notice {
    tone: NoticeTone,
    title: Str,
    detail: Str,
}

impl Notice {
    const fn muted(title: &'static str) -> Self {
        Self { tone: NoticeTone::Muted, title: Str::from_static(title), detail: Str::empty() }
    }
}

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
        min_width: px(0.0),
        min_height: px(0.0),
    }
    canvas(p: &Palette) {
        width: fill,
        height: fill,
        min_width: px(0.0),
        min_height: px(0.0),
        colour: p.ink(Ink::Divider),
    }
    notice_card(p: &Palette, tone: NoticeTone): surfaced(p, Surface::Raised, tone.border()) {
        align_self: SelfAlign::Own(Alignment::Center),
        justify_self: SelfAlign::Own(Alignment::Center),
        align_items: Alignment::Stretch,
        margin: Edges::all(Length::Pixels(Spacing::Sm.pixels())),
        padding: Spacing::pad_xy(Spacing::Md, Spacing::Sm),
        gap: Spacing::Xs.gap_rows(),
        radius: RADIUS_CONTROL_PIXELS,
        min_width: px(0.0),
        max_width: px(MOST_NOTICE_WIDTH_PIXELS),
        overflow: Overflow::Clip,
    }
    notice_title(p: &Palette, tone: NoticeTone): mono_small(p, tone.title_ink()) {
        min_width: px(0.0),
        text_align: Align::Centre,
        text_flow: Flow::BreakWord,
    }
    notice_detail(p: &Palette): body_small(p, Ink::Dim) {
        min_width: px(0.0),
        text_align: Align::Centre,
        text_flow: Flow::BreakWord,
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
            ChromeButton { show: self.shows_ground_toggle(), palette: palette, tone: Tone::selected_if(self.state.show_ground()), click => self.toggle_ground(), "Ground" }
            Dropdown { palette: palette, options: Viewport::mood_options(), chosen: self.mood_option(), choose => self.choose_mood() }
        }
        Stack { style: picture,
            StageCanvas { style: canvas(&palette), texture: self.state.texture(), steer => self.steer() }
            Column { show: self.has_notice(), style: notice_card(&palette, self.notice_tone()),
                Text { style: notice_title(&palette, self.notice_tone()), text: self.notice_title() }
                Text { show: self.has_notice_detail(), style: notice_detail(&palette), text: self.notice_detail() }
            }
        }
        Row { show: self.shows_bottom_bar(), style: bar(&palette),
            Row { show: self.shows_playback(), style: play_slot,
                ChromeButton { palette: palette, tone: Tone::selected_if(self.state.is_paused()), click => self.toggle_pause(), if self.state.is_paused() { "Play" } else { "Pause" } }
            }
            ChromeButton { show: self.shows_playback(), palette: palette, tone: self.step_tone(), click => self.step(), "Step" }
            SegmentedControl { .., show: self.shows_playback(), palette: palette, options: Viewport::speed_segments(), selected: self.speed_segment(), choose => self.choose_speed() }
            RuleV { show: self.shows_playback(), palette: palette }
            SegmentedControl { .., show: self.shows_locomotion(), palette: palette, options: Viewport::mode_segments(), selected: self.mode_segment(), choose => self.choose_mode() }
            Row { show: self.shows_locomotion(), style: number_slot,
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
            Row { show: self.shows_wind(), style: number_slot,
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
        let resized = CanvasEvent::resized(&laid, self.state.canvas_size());
        self.state.set_canvas_rect(laid.content);

        resized.map(|event| self.state.on_canvas(event))
    }

    /// Maps `stage_point` (in the screen's pixel coordinates) into normalized `[0.0, 1.0]` UV coordinates inside the
    /// laid-out 3D canvas, returning `None` when the canvas is unlaid or `stage_point` lies outside it (for example on
    /// the toolbar or drawer).
    #[must_use]
    pub fn canvas_uv_at(&self, stage_point: Vec2) -> Option<Vec2> {
        self.state.canvas_uv_at(stage_point)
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

    const fn shows_ground_toggle(&self) -> bool {
        self.state.controls().shows_ground_toggle()
    }

    const fn shows_bottom_bar(&self) -> bool {
        self.state.controls().shows_bottom_bar()
    }

    const fn shows_playback(&self) -> bool {
        self.state.controls().shows_playback()
    }

    const fn shows_locomotion(&self) -> bool {
        self.state.controls().shows_locomotion()
    }

    const fn shows_wind(&self) -> bool {
        self.state.controls().shows_wind()
    }

    /// A step is of a paused stage alone, and its button stays where it is.
    const fn step_tone(&self) -> Tone {
        Tone::when(self.state.is_paused(), Tone::Neutral, Tone::Disabled)
    }

    /// What is written over the canvas while the stage or asset is not ready, and none once live and loaded.
    fn notice(&self) -> Option<Notice> {
        let asset = self.asset_notice();
        match self.state.picture() {
            StagePicture::Refused => Some(Notice::muted("The stage draws no picture here")),
            StagePicture::Waiting => Some(asset.unwrap_or_else(|| Notice::muted("Waiting for the stage"))),
            StagePicture::Live { .. } => asset,
        }
    }

    fn asset_notice(&self) -> Option<Notice> {
        let status = self.state.asset();
        match status {
            AssetStatus::Empty | AssetStatus::Loaded => None,
            AssetStatus::Loading => Some(Notice::muted("Baking…")),
            AssetStatus::OutdatedLayout { detail } => {
                Some(Notice { tone: NoticeTone::Warn, title: Str::from_static(status.title()), detail: detail.clone() })
            }
            AssetStatus::WrongKind { detail } | AssetStatus::MissingFile { detail } | AssetStatus::Error { detail } => {
                Some(Notice {
                    tone: NoticeTone::Error,
                    title: Str::from_static(status.title()),
                    detail: detail.clone(),
                })
            }
        }
    }

    fn has_notice(&self) -> bool {
        self.notice().is_some()
    }

    fn notice_tone(&self) -> NoticeTone {
        self.notice().map_or(NoticeTone::Muted, |notice| notice.tone)
    }

    fn notice_title(&self) -> Str {
        self.notice().map_or_else(Str::empty, |notice| notice.title)
    }

    fn has_notice_detail(&self) -> bool {
        self.notice().is_some_and(|notice| !notice.detail.is_empty())
    }

    fn notice_detail(&self) -> Str {
        self.notice().map_or_else(Str::empty, |notice| notice.detail)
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

#[cfg(test)]
mod tests {
    use super::{Notice, NoticeTone, Viewport};
    use crate::driver::Fitting;
    use crate::state::{AssetStatus, ViewerState};
    use aethereal_actor::Answered;
    use aethereal_data::text;
    use aethereal_ichor_render::{EntityId, Output};
    use aethereal_render::frame::Size;
    use aethereal_render::texture::TextureId;
    use aethereal_ui::Str;

    const SIZE: Size = Size { width: 640, height: 360 };

    fn live_viewport() -> Viewport {
        let mut state = ViewerState::new(EntityId(1));
        let texture = TextureId::for_test(7);
        state.fitted(&Answered::Yes(Output::Texture(texture)), Fitting { size: SIZE });

        Viewport::new(state)
    }

    #[test]
    fn notice_surfaces_stage_and_asset_status_and_hides_when_live_and_loaded() {
        // Catches a viewport that hides baking or load errors behind an empty live canvas, leaves a notice over a
        // loaded character, or reports OutdatedLayout with the same error tone as an unrecoverable load failure.
        let mut waiting = Viewport::new(ViewerState::new(EntityId(1)));
        assert_eq!(waiting.notice(), Some(Notice::muted("Waiting for the stage")));
        waiting.state_mut().set_asset(AssetStatus::Loading);
        assert_eq!(waiting.notice(), Some(Notice::muted("Baking…")));

        let mut refused = Viewport::new(ViewerState::new(EntityId(1)));
        refused.state_mut().fitted(&Answered::Yes(Output::Renderer), Fitting { size: SIZE });
        refused.state_mut().set_asset(AssetStatus::Loading);
        assert_eq!(refused.notice(), Some(Notice::muted("The stage draws no picture here")));

        let mut live = live_viewport();
        assert_eq!(live.notice(), None, "live with empty asset status stays clear");

        live.state_mut().set_asset(AssetStatus::Loading);
        assert_eq!(live.notice(), Some(Notice::muted("Baking…")));

        live.state_mut().set_asset(AssetStatus::Loaded);
        assert_eq!(live.notice(), None, "live and loaded hides notice completely");

        let detail = text!("form.bin: rebuild the file");
        live.state_mut().set_asset(AssetStatus::OutdatedLayout { detail: detail.clone() });
        assert_eq!(
            live.notice(),
            Some(Notice {
                tone: NoticeTone::Warn,
                title: Str::from_static("Rebuild from source"),
                detail: detail.clone(),
            })
        );

        let errors = [
            (AssetStatus::WrongKind { detail: detail.clone() }, "Wrong kind"),
            (AssetStatus::MissingFile { detail: detail.clone() }, "Missing file"),
            (AssetStatus::Error { detail: detail.clone() }, "Not loaded"),
        ];
        for (status, expected_title) in errors {
            live.state_mut().set_asset(status);
            assert_eq!(
                live.notice(),
                Some(Notice {
                    tone: NoticeTone::Error,
                    title: Str::from_static(expected_title),
                    detail: detail.clone(),
                })
            );
        }
    }
}
