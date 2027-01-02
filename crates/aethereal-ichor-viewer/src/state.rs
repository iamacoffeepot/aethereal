//! All that a viewer shows, and what each change of it has the stage do.

use crate::camera::{CameraPreset, OrbitCamera};
use crate::canvas::CanvasEvent;
use crate::driver::{Fitting, Laying, StageCommand};
use crate::playback::{FRAME_NANOS, LocomotionMode, MOST_LOCOMOTION_METERS_PER_SECOND, SpeedPreset};
use aethereal_actor::Answered;
use aethereal_data::{EnvelopeError, FrameError, Plain, Str, text};
use aethereal_ichor_asset::AssetError;
use aethereal_ichor_mesh::Detail;
use aethereal_ichor_render::{
    Direct, EntityId, GroundRefused, Grounded, Output, Resize, SetMood, SetTimeScale, SetWind, StepStage, StorybookMood,
};
use aethereal_ichor_rig::{Intent, STEP_NANOS, Wind};
use aethereal_math::{Aabb, Rect2, Vec2, Vec3};
use aethereal_render::frame::Size;
use aethereal_render::texture::TextureId;
use aethereal_ui::widgets::Texture;
use alloc::vec;
use alloc::vec::Vec;
use core::f32::consts::PI;
use core::time::Duration;

/// The strongest wind it asks for, in metres a second: a fresh one.
pub const MOST_WIND_METERS_PER_SECOND: f32 = 12.0;

/// How much of a wind comes and goes.
const GUSTS: f32 = 0.5;

/// How long a change of mood takes.
const MOOD_NANOS: u64 = 400_000_000;

/// How much nearer one notch of the wheel goes.
const ZOOM_PER_STEP: f32 = 1.1;

/// The height a drag is measured against until the canvas is laid out.
const UNLAID_PIXELS: f32 = 480.0;

/// How long the camera takes to come up to the character's speed. A character does not start or stop at once, and one
/// that is followed as if it did is left behind or run into.
const FOLLOWING_SECONDS: f32 = 1.0 / 3.0;

/// The most of the stage's time that a character takes up in one frame, as `SetTimeScale` says. One that a slow frame
/// leaves behind is not to be run ahead of.
const MOST_FOLLOWED_NANOS: u64 = 8 * STEP_NANOS;

/// How near its wanted speed the camera's is before it is taken to be it, in metres a second.
const SAME_SPEED_METERS_PER_SECOND: f32 = 1.0e-3;

/// The picture that the stage draws, as the viewer last heard.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Plain)]
#[kind(name = "ichor.viewer.stage_picture")]
pub enum StagePicture {
    /// The stage has not said yet.
    #[default]
    Waiting,
    /// It is drawn into this texture.
    Live { texture: TextureId, size: Size },
    /// The stage draws into no texture that can be shown here.
    Refused,
}

/// How the canvas was last laid out.
#[derive(Debug, Clone, Copy, PartialEq, Default, Plain)]
#[kind(name = "ichor.viewer.canvas_box")]
enum CanvasBox {
    #[default]
    Unlaid,
    /// At this rectangle and whole-pixel size, in the screen's own pixels.
    Laid { rect: Rect2, size: Size },
}

/// Which way the camera is turned.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "ichor.viewer.viewpoint")]
enum Viewpoint {
    Preset(CameraPreset),
    /// As it was dragged, or as the turntable took it.
    Free,
}

/// Which toolbar controls are relevant for the asset opened in a [`Viewport`](crate::Viewport).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Plain)]
#[kind(name = "ichor.viewer.controls")]
pub enum ViewerControls {
    /// Rigged character or animated scene: camera, ground toggle, mood, playback, locomotion, and wind.
    #[default]
    Character,
    /// Static prop or sculpt: camera, ground toggle, mood, and wind (no playback or locomotion).
    Static,
    /// Authored terrain heightfield: camera, mood, and wind (no ground toggle, playback, or locomotion).
    Terrain,
    /// Material lookdev showcase: camera, ground toggle, and mood (no playback, locomotion, or wind).
    Material,
}

impl ViewerControls {
    /// Whether the top bar shows the studio floor toggle.
    #[must_use]
    pub const fn shows_ground_toggle(self) -> bool {
        matches!(self, Self::Character | Self::Static | Self::Material)
    }

    /// Whether the bottom bar shows play/pause, step, and time-scale controls.
    #[must_use]
    pub const fn shows_playback(self) -> bool {
        matches!(self, Self::Character)
    }

    /// Whether the bottom bar shows locomotion gait and speed controls.
    #[must_use]
    pub const fn shows_locomotion(self) -> bool {
        matches!(self, Self::Character)
    }

    /// Whether the bottom bar shows wind controls.
    #[must_use]
    pub const fn shows_wind(self) -> bool {
        matches!(self, Self::Character | Self::Static | Self::Terrain)
    }

    /// Whether any bottom-bar control is visible.
    #[must_use]
    pub const fn shows_bottom_bar(self) -> bool {
        self.shows_playback() || self.shows_locomotion() || self.shows_wind()
    }
}

/// What became of the asset that was last opened.
#[derive(Debug, Clone, PartialEq, Eq, Default, Plain)]
#[kind(name = "ichor.viewer.asset_status")]
pub enum AssetStatus {
    /// None was.
    #[default]
    Empty,
    /// It is being read, or entered.
    Loading,
    /// It is on the stage.
    Loaded,
    /// A file of it was written by another release, and is to be made again from its source.
    OutdatedLayout { detail: Str },
    /// It, or a file of it, is of another kind than it is to be. Making it again would not help.
    WrongKind { detail: Str },
    /// A file that it needs is not there.
    MissingFile { detail: Str },
    /// Anything else.
    Error { detail: Str },
}

impl AssetStatus {
    /// What it is, in a few words.
    #[must_use]
    pub const fn title(&self) -> &'static str {
        match self {
            Self::Empty => "No asset open",
            Self::Loading => "Loading",
            Self::Loaded => "Loaded",
            Self::OutdatedLayout { .. } => "Rebuild from source",
            Self::WrongKind { .. } => "Wrong kind",
            Self::MissingFile { .. } => "Missing file",
            Self::Error { .. } => "Not loaded",
        }
    }

    /// Why, where something went wrong, and nothing where it did not.
    #[must_use]
    pub fn detail(&self) -> Str {
        match self {
            Self::Empty | Self::Loading | Self::Loaded => Str::empty(),
            Self::OutdatedLayout { detail }
            | Self::WrongKind { detail }
            | Self::MissingFile { detail }
            | Self::Error { detail } => detail.clone(),
        }
    }
}

impl From<&AssetError> for AssetStatus {
    fn from(error: &AssetError) -> Self {
        let detail = text!("{error}");
        if error.is_outdated() {
            return Self::OutdatedLayout { detail };
        }

        match error.cause() {
            AssetError::WrongKind { .. } | AssetError::Slot(EnvelopeError::Inner(FrameError::WrongKind { .. })) => {
                Self::WrongKind { detail }
            }
            AssetError::NoManifest | AssetError::MissingFile | AssetError::EmptySlot(_) => Self::MissingFile { detail },
            _ => Self::Error { detail },
        }
    }
}

/// What a viewer shows of one character on a stage.
///
/// Each method that changes it answers with the one [`StageCommand`] that has the stage follow. It is plain data, for an
/// actor's state to hold.
#[expect(clippy::struct_excessive_bools, reason = "switches the viewer's controls set one by one, in any mix")]
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "ichor.viewer.state")]
pub struct ViewerState {
    entity: EntityId,
    camera: OrbitCamera,
    /// Where the camera goes back to.
    home: OrbitCamera,
    viewpoint: Viewpoint,
    turntable_enabled: bool,
    is_paused: bool,
    is_suspended: bool,
    speed_preset: SpeedPreset,
    step_delta_nanos: u64,
    /// What was stepped since the camera last followed, in the stage's time.
    stepped_nanos: u64,
    locomotion_meters_per_second: f32,
    /// How fast the camera goes along with the character.
    following_meters_per_second: f32,
    wind_meters_per_second: f32,
    mood_preset: StorybookMood,
    detail: Detail,
    show_ground: bool,
    controls: ViewerControls,
    picture: StagePicture,
    canvas: CanvasBox,
    asset: AssetStatus,
}

impl ViewerState {
    /// A viewer of `entity`, as a stage opens: at full speed, in a still air, on level ground.
    #[must_use]
    pub fn new(entity: EntityId) -> Self {
        Self {
            entity,
            camera: OrbitCamera::default(),
            home: OrbitCamera::default(),
            viewpoint: Viewpoint::Preset(CameraPreset::default()),
            turntable_enabled: false,
            is_paused: false,
            is_suspended: false,
            speed_preset: SpeedPreset::default(),
            step_delta_nanos: FRAME_NANOS,
            stepped_nanos: 0,
            locomotion_meters_per_second: 0.0,
            following_meters_per_second: 0.0,
            wind_meters_per_second: 0.0,
            mood_preset: StorybookMood::default(),
            detail: Detail { cell_meters: 0.01, halvings: 2 },
            show_ground: true,
            controls: ViewerControls::default(),
            picture: StagePicture::default(),
            canvas: CanvasBox::default(),
            asset: AssetStatus::default(),
        }
    }

    /// Where it is seen from.
    #[must_use]
    pub const fn camera(&self) -> &OrbitCamera {
        &self.camera
    }

    /// The preset the camera was turned to, until it is turned by hand or by the turntable.
    #[must_use]
    pub const fn camera_preset(&self) -> Option<CameraPreset> {
        match self.viewpoint {
            Viewpoint::Preset(preset) => Some(preset),
            Viewpoint::Free => None,
        }
    }

    /// Whether the turntable goes round.
    #[must_use]
    pub const fn turntable_enabled(&self) -> bool {
        self.turntable_enabled
    }

    /// Whether the stage's time stands.
    #[must_use]
    pub const fn is_paused(&self) -> bool {
        self.is_paused
    }

    /// How fast the stage's time goes when it does.
    #[must_use]
    pub const fn speed_preset(&self) -> SpeedPreset {
        self.speed_preset
    }

    /// How fast the character is sent, in metres a second.
    #[must_use]
    pub const fn locomotion_speed(&self) -> f32 {
        self.locomotion_meters_per_second
    }

    /// How it goes at that speed.
    #[must_use]
    pub fn locomotion_mode(&self) -> LocomotionMode {
        LocomotionMode::of(self.locomotion_meters_per_second)
    }

    /// How hard the wind blows, in metres a second.
    #[must_use]
    pub const fn wind_strength(&self) -> f32 {
        self.wind_meters_per_second
    }

    /// The stage's mood.
    #[must_use]
    pub const fn mood_preset(&self) -> StorybookMood {
        self.mood_preset
    }

    /// How finely an asset opened here is to be baked, for `load_character`.
    #[must_use]
    pub const fn detail(&self) -> Detail {
        self.detail
    }

    /// Whether there is ground.
    #[must_use]
    pub const fn show_ground(&self) -> bool {
        self.show_ground
    }

    /// Which toolbar controls are active for this viewer.
    #[must_use]
    pub const fn controls(&self) -> ViewerControls {
        self.controls
    }

    /// Selects which toolbar controls are relevant for the opened asset kind.
    pub const fn set_controls(&mut self, controls: ViewerControls) {
        self.controls = controls;
    }

    /// The picture the stage draws.
    #[must_use]
    pub const fn picture(&self) -> StagePicture {
        self.picture
    }

    /// What became of the asset last opened.
    #[must_use]
    pub const fn asset(&self) -> &AssetStatus {
        &self.asset
    }

    /// The texture to show, if the stage has said which.
    #[must_use]
    pub const fn texture(&self) -> Option<Texture> {
        match self.picture {
            StagePicture::Live { texture, size } => {
                Some(Texture { id: texture, width: size.width, height: size.height })
            }
            StagePicture::Waiting | StagePicture::Refused => None,
        }
    }

    /// Everything it shows, for a stage that was told none of it.
    #[must_use]
    pub fn opening(&self) -> Vec<StageCommand> {
        let mut commands = vec![
            self.look(),
            self.time_scale(),
            StageCommand::SetSuspended(self.is_suspended),
            StageCommand::Mood(SetMood { mood: self.mood_preset, over_nanos: 0 }),
            self.wind(),
        ];
        if self.controls.shows_ground_toggle() {
            commands.push(StageCommand::Ground { is_shown: self.show_ground });
        }
        if self.controls.shows_locomotion() {
            commands.push(self.direct());
        }
        if let CanvasBox::Laid { size, .. } = self.canvas {
            if size.width > 0 && size.height > 0 {
                commands.push(StageCommand::Resize(Resize { size }));
            }
        }

        commands
    }

    /// Has the camera do what was done to the canvas, or the stage draw at the canvas's size.
    #[must_use]
    pub fn on_canvas(&mut self, event: CanvasEvent) -> StageCommand {
        match event {
            CanvasEvent::Orbit { delta_x_pixels, delta_y_pixels } => {
                // A drag from one side of the picture to the other is half a turn, and what is dragged goes with it.
                let radians_per_pixel = PI / self.canvas_pixels();
                self.camera.orbit(-delta_x_pixels * radians_per_pixel, delta_y_pixels * radians_per_pixel);
                self.viewpoint = Viewpoint::Free;
            }
            CanvasEvent::Pan { delta_x_pixels, delta_y_pixels } => {
                let height_meters = 2.0 * libm::tanf(self.camera.vertical_radians() * 0.5);
                let meters_per_pixel = height_meters / self.canvas_pixels();
                self.camera.pan(-delta_x_pixels * meters_per_pixel, delta_y_pixels * meters_per_pixel);
            }
            CanvasEvent::Zoom { delta_steps } => self.camera.zoom(libm::powf(ZOOM_PER_STEP, delta_steps)),
            CanvasEvent::Resized(size) => {
                let rect = match self.canvas {
                    CanvasBox::Laid { rect, .. } => rect,
                    #[expect(clippy::cast_precision_loss, reason = "viewport sides fit comfortably in f32")]
                    CanvasBox::Unlaid => {
                        Rect2 { min: Vec2::ZERO, max: Vec2::new(size.width as f32, size.height as f32) }
                    }
                };
                self.canvas = CanvasBox::Laid { rect, size };

                return StageCommand::Resize(Resize { size });
            }
        }

        self.look()
    }

    /// The canvas's size as it was last laid out, and none before.
    #[must_use]
    pub const fn canvas_size(&self) -> Size {
        match self.canvas {
            CanvasBox::Unlaid => Size { width: 0, height: 0 },
            CanvasBox::Laid { size, .. } => size,
        }
    }

    /// Updates the laid-out canvas rectangle in the enclosing screen's pixel coordinates while preserving any
    /// previously negotiated render-target size.
    pub fn set_canvas_rect(&mut self, rect: Rect2) {
        let valid = rect.min.x.is_finite()
            && rect.min.y.is_finite()
            && rect.max.x.is_finite()
            && rect.max.y.is_finite()
            && rect.width() > 0.0
            && rect.height() > 0.0;
        if !valid {
            return;
        }
        let size = self.canvas_size();
        self.canvas = CanvasBox::Laid { rect, size };
    }

    /// The canvas's laid-out rectangle in screen pixel coordinates, or `None` before layout.
    #[must_use]
    pub const fn canvas_rect(&self) -> Option<Rect2> {
        match self.canvas {
            CanvasBox::Unlaid => None,
            CanvasBox::Laid { rect, .. } => Some(rect),
        }
    }

    /// Maps a point in the enclosing screen's pixel coordinates into normalized `[0.0, 1.0]` UV coordinates inside
    /// the laid-out 3D canvas, returning `None` when unlaid or when `stage_point` falls outside the canvas.
    #[must_use]
    pub fn canvas_uv_at(&self, stage_point: Vec2) -> Option<Vec2> {
        let CanvasBox::Laid { rect, .. } = self.canvas else {
            return None;
        };
        let size = rect.size();
        if !(stage_point.x.is_finite() && stage_point.y.is_finite() && size.x > 0.0 && size.y > 0.0) {
            return None;
        }
        if stage_point.x < rect.min.x
            || stage_point.x > rect.max.x
            || stage_point.y < rect.min.y
            || stage_point.y > rect.max.y
        {
            return None;
        }

        Some(Vec2::new((stage_point.x - rect.min.x) / size.x, (stage_point.y - rect.min.y) / size.y))
    }

    /// Turns the camera to `preset`, and stops the turntable, which would turn it away again.
    #[must_use]
    pub fn turn_to(&mut self, preset: CameraPreset) -> StageCommand {
        self.camera.turn_to(preset);
        self.viewpoint = Viewpoint::Preset(preset);
        self.turntable_enabled = false;

        self.look()
    }

    /// Puts the camera back where the character was last framed, along with it if it has gone on since.
    #[must_use]
    pub fn reset_camera(&mut self) -> StageCommand {
        self.camera = self.home;

        self.turn_to(CameraPreset::default())
    }

    /// Has the camera see all of `aabb`, and go back there when it is reset.
    #[must_use]
    pub fn frame(&mut self, aabb: Aabb) -> StageCommand {
        self.camera.frame_aabb(aabb, self.camera.vertical_radians());
        self.home = self.camera;

        self.look()
    }

    /// Starts the turntable, or stops it.
    pub const fn toggle_turntable(&mut self) {
        self.turntable_enabled = !self.turntable_enabled;
    }

    /// Stops the stage's time, or has it go on.
    #[must_use]
    pub const fn toggle_pause(&mut self) -> StageCommand {
        self.is_paused = !self.is_paused;

        self.time_scale()
    }

    /// Has the stage rest while nobody sees the viewer, or wake. Whether its time is paused is kept beside it.
    #[must_use]
    pub const fn set_suspended(&mut self, suspended: bool) -> StageCommand {
        self.is_suspended = suspended;

        StageCommand::SetSuspended(suspended)
    }

    /// Has the stage's time go at `preset`, once it goes.
    #[must_use]
    pub const fn set_speed(&mut self, preset: SpeedPreset) -> StageCommand {
        self.speed_preset = preset;

        self.time_scale()
    }

    /// Has one frame pass on a stage that is paused. On one that is not, a step would be lost among the frames.
    #[must_use]
    pub fn step(&mut self) -> Option<StageCommand> {
        if !self.is_paused {
            return None;
        }

        self.stepped_nanos = self.stepped_nanos.saturating_add(self.step_delta_nanos);
        Some(StageCommand::Step(StepStage { delta_nanos: self.step_delta_nanos }))
    }

    /// Sends the character ahead at `meters_per_second`.
    #[must_use]
    pub fn set_locomotion_speed(&mut self, meters_per_second: f32) -> StageCommand {
        self.locomotion_meters_per_second = within(meters_per_second, MOST_LOCOMOTION_METERS_PER_SECOND);

        self.direct()
    }

    /// Has the wind blow at `meters_per_second`, across the way the character goes.
    #[must_use]
    pub fn set_wind_strength(&mut self, meters_per_second: f32) -> StageCommand {
        self.wind_meters_per_second = within(meters_per_second, MOST_WIND_METERS_PER_SECOND);

        self.wind()
    }

    /// Has the stage take on `mood`.
    #[must_use]
    pub const fn set_mood(&mut self, mood: StorybookMood) -> StageCommand {
        self.mood_preset = mood;

        StageCommand::Mood(SetMood { mood, over_nanos: MOOD_NANOS })
    }

    /// Has what is opened next baked to `detail`.
    pub const fn set_detail(&mut self, detail: Detail) {
        self.detail = detail;
    }

    /// Lays the ground, or takes it away.
    #[must_use]
    pub const fn toggle_ground(&mut self) -> StageCommand {
        self.show_ground = !self.show_ground;

        StageCommand::Ground { is_shown: self.show_ground }
    }

    /// Takes in what became of the asset that is being opened.
    pub fn set_asset(&mut self, status: AssetStatus) {
        self.asset = status;
    }

    /// Takes in what a [`StageCommand::Resize`] was answered with. A size that is refused leaves the picture there was.
    pub fn fitted(&mut self, answered: &Answered<Output>, fitting: Fitting) {
        let texture = match answered {
            Answered::Yes(output) => output.texture(),
            Answered::No(_) => None,
        };
        self.picture = match (texture, self.picture) {
            (Some(texture), _) => StagePicture::Live { texture, size: fitting.size },
            (None, live @ StagePicture::Live { .. }) => live,
            (None, _) => StagePicture::Refused,
        };
    }

    /// Takes in what a [`StageCommand::Ground`] was answered with: refused, the ground is as it was before, unless
    /// another was asked for since.
    pub fn grounded(&mut self, answered: &Answered<Grounded>, laying: Laying) {
        let is_laid = matches!(answered, Answered::Yes(Grounded::Set | Grounded::Refused(GroundRefused::Superseded)));
        if !is_laid {
            self.show_ground = !laying.is_shown;
        }
    }

    /// Goes on by `delta_nanos` of the engine's time: the turntable turns, though the stage is paused, and the camera
    /// goes along with the character in the stage's own time. The answer is none where the camera did not move.
    ///
    /// The stage does not say where a character is. This goes by how fast it was sent, so one that walks is a little
    /// ahead of the middle or behind it as it starts and stops. While the stage is suspended nobody goes anywhere, and
    /// what was stepped waits with the stage's own steps.
    #[must_use]
    pub fn advance(&mut self, delta_nanos: u64) -> Option<StageCommand> {
        if self.is_suspended {
            return None;
        }

        let passed = Duration::from_nanos(delta_nanos).mul_f32(self.scale());
        let stepped = Duration::from_nanos(self.stepped_nanos);
        self.stepped_nanos = 0;

        let followed = passed.saturating_add(stepped).min(Duration::from_nanos(MOST_FOLLOWED_NANOS));
        let meters = self.follow_for(followed.as_secs_f32());
        let is_going = meters != 0.0;
        if is_going {
            self.camera.follow(Vec3::Z * meters);
            self.home.follow(Vec3::Z * meters);
        }
        if self.turntable_enabled {
            self.camera.advance_turntable(delta_nanos);
            self.viewpoint = Viewpoint::Free;
        }

        (is_going || self.turntable_enabled).then(|| self.look())
    }

    /// How far the camera goes along in `seconds`, coming up to the speed the character was sent at meanwhile.
    fn follow_for(&mut self, seconds: f32) -> f32 {
        let wanted = self.locomotion_meters_per_second;
        let short = self.following_meters_per_second - wanted;
        let left = libm::expf(-seconds / FOLLOWING_SECONDS);
        let is_there = (short * left).abs() < SAME_SPEED_METERS_PER_SECOND;
        self.following_meters_per_second = if is_there {
            wanted
        } else {
            wanted + short * left
        };

        wanted * seconds + short * FOLLOWING_SECONDS * (1.0 - left)
    }

    /// The canvas's height, in the pixels a drag is told in.
    fn canvas_pixels(&self) -> f32 {
        match self.canvas {
            CanvasBox::Unlaid => UNLAID_PIXELS,
            #[expect(clippy::cast_precision_loss, reason = "a picture's sides are small")]
            CanvasBox::Laid { size, .. } => size.height.max(1) as f32,
        }
    }

    const fn scale(&self) -> f32 {
        if self.is_paused {
            0.0
        } else {
            self.speed_preset.scale()
        }
    }

    fn look(&self) -> StageCommand {
        StageCommand::Look(self.camera.to_look())
    }

    const fn time_scale(&self) -> StageCommand {
        StageCommand::TimeScale(SetTimeScale { scale: self.scale() })
    }

    fn direct(&self) -> StageCommand {
        let intent = Intent { velocity: Vec3::Z * self.locomotion_meters_per_second, ..Intent::REST };
        StageCommand::Direct(Direct { entity: self.entity, intent })
    }

    fn wind(&self) -> StageCommand {
        let wind = if self.wind_meters_per_second > 0.0 {
            Wind { velocity: Vec3::X * self.wind_meters_per_second, gusts: GUSTS }
        } else {
            Wind::STILL
        };

        StageCommand::Wind(SetWind { wind })
    }
}

/// `value` from 0 to `most`, and 0 where it is not a number.
const fn within(value: f32, most: f32) -> f32 {
    if value.is_nan() {
        0.0
    } else {
        value.clamp(0.0, most)
    }
}

#[cfg(test)]
mod tests {
    use super::{AssetStatus, MOOD_NANOS, StagePicture, ViewerState};
    use crate::camera::{CameraPreset, OrbitCamera};
    use crate::canvas::CanvasEvent;
    use crate::driver::{Fitting, Laying, StageCommand};
    use crate::playback::{FRAME_NANOS, LocomotionMode, SpeedPreset};
    use aethereal_actor::{Answered, Unanswered};
    use aethereal_data::{EnvelopeError, FrameError, Kind, MigrateError, text};
    use aethereal_ichor_asset::{AssetError, AssetKind};
    use aethereal_ichor_render::{
        EntityId, GroundRefused, Grounded, Look, Output, Resize, SetMood, SetTimeScale, StepStage, StorybookMood,
    };
    use aethereal_ichor_rig::{Intent, RigSpec};
    use aethereal_ichor_sdf::Form;
    use aethereal_math::{Aabb, Vec3};
    use aethereal_render::frame::Size;
    use aethereal_render::texture::TextureId;

    const ENTITY: EntityId = EntityId(7);

    const SIZE: Size = Size { width: 640, height: 360 };

    fn scale(scale: f32) -> StageCommand {
        StageCommand::TimeScale(SetTimeScale { scale })
    }

    fn look_of(command: &StageCommand) -> Look {
        match command {
            StageCommand::Look(look) => *look,
            other => panic!("a look, not {other:?}"),
        }
    }

    fn intent_of(command: StageCommand) -> Intent {
        match command {
            StageCommand::Direct(direct) => {
                assert_eq!(direct.entity, ENTITY);
                direct.intent
            }
            other => panic!("an intent, not {other:?}"),
        }
    }

    #[test]
    fn a_pause_holds_time_and_keeps_the_speed_it_goes_on_at() {
        // Catches a pause that forgets the speed, and a speed picked while paused that starts the stage again.
        let mut state = ViewerState::new(ENTITY);
        assert_eq!(state.set_speed(SpeedPreset::Quarter), scale(0.25));
        assert_eq!(state.toggle_pause(), scale(0.0));
        assert_eq!(state.set_speed(SpeedPreset::Tenth), scale(0.0));
        assert_eq!(state.toggle_pause(), scale(0.1));
        assert_eq!(state.set_speed(SpeedPreset::Half), scale(0.5));
        assert_eq!(state.set_speed(SpeedPreset::Normal), scale(1.0));
    }

    #[test]
    fn only_a_paused_stage_is_stepped() {
        // Catches a step added to a stage that runs, where it is a jump.
        let mut state = ViewerState::new(ENTITY);
        assert_eq!(state.step(), None);

        let _ = state.toggle_pause();
        assert_eq!(state.step(), Some(StageCommand::Step(StepStage { delta_nanos: FRAME_NANOS })));
    }

    #[test]
    fn a_character_is_sent_the_way_it_faces_and_the_wind_across_it() {
        // Catches a walk sent backward, a mode whose speed is not the one sent, a speed the rig cannot keep, and a wind that
        // the stage refuses.
        let mut state = ViewerState::new(ENTITY);
        for mode in LocomotionMode::ALL {
            let intent = intent_of(state.set_locomotion_speed(mode.meters_per_second()));
            assert_eq!(intent, Intent { velocity: Vec3::Z * mode.meters_per_second(), ..Intent::REST });
            assert_eq!(state.locomotion_mode(), mode);
        }
        for (asked, kept) in [(1.0e9, 5.0), (-3.0, 0.0), (f32::NAN, 0.0)] {
            assert_eq!(intent_of(state.set_locomotion_speed(asked)).velocity.z, kept);
        }

        for (asked, kept) in [(6.0, 6.0), (0.0, 0.0), (f32::INFINITY, 12.0), (f32::NAN, 0.0)] {
            let StageCommand::Wind(set) = state.set_wind_strength(asked) else {
                panic!("a wind");
            };
            assert!(set.wind.is_sound());
            assert_eq!(set.wind.velocity, Vec3::X * kept);
        }
    }

    #[test]
    fn a_stage_told_the_opening_shows_what_the_viewer_does() {
        // Catches a setting left out of the opening, so that a stage begun after the viewer was changed shows another
        // scene than its controls say.
        let mut state = ViewerState::new(ENTITY);
        let changes = [
            state.turn_to(CameraPreset::Behind),
            state.set_speed(SpeedPreset::Half),
            state.set_suspended(true),
            state.set_wind_strength(3.0),
            state.toggle_ground(),
            state.set_locomotion_speed(1.0),
            state.on_canvas(CanvasEvent::Resized(SIZE)),
        ];
        let mood = state.set_mood(StorybookMood::MoonlitDream);
        assert_eq!(mood, StageCommand::Mood(SetMood { mood: StorybookMood::MoonlitDream, over_nanos: MOOD_NANOS }));

        let opening = state.opening();
        for change in &changes {
            assert!(opening.contains(change), "{change:?} is left out");
        }
        assert!(opening.contains(&StageCommand::Mood(SetMood { mood: StorybookMood::MoonlitDream, over_nanos: 0 })));
        assert_eq!(opening.len(), changes.len() + 1);
    }

    #[test]
    fn a_drag_takes_the_character_with_the_pointer() {
        // Catches a drag that turns or moves the picture against the pointer, or by another share of a canvas of another
        // size.
        for height in [360, 1440] {
            let mut state = ViewerState::new(ENTITY);
            let _ = state.on_canvas(CanvasEvent::Resized(Size { width: 640, height }));
            let _ = state.turn_to(CameraPreset::Front);
            let half = f32::from(u16::try_from(height).unwrap_or(u16::MAX)) * 0.5;

            // Dragged half its height to the right, a character seen from the front shows its right side.
            let turned = look_of(&state.on_canvas(CanvasEvent::Orbit { delta_x_pixels: half, delta_y_pixels: 0.0 }));
            assert!(turned.eye.translation.x < -4.0, "{height}: {turned:?}");
            assert_eq!(state.camera_preset(), None);

            // Dragged up half its height, what was in the middle is at the top edge, so the camera is that much lower.
            let _ = state.turn_to(CameraPreset::Front);
            let before = *state.camera();
            let _ = state.on_canvas(CanvasEvent::Pan { delta_x_pixels: 0.0, delta_y_pixels: -half });
            let expected = before.distance_meters() * libm::tanf(before.vertical_radians() * 0.5);
            let lowered = (before.target() - state.camera().target()).length();
            assert!((lowered - expected).abs() < 1.0e-3, "{height}: {lowered} for {expected}");
            assert!(state.camera().target().y < before.target().y);
        }
    }

    #[test]
    fn a_reset_goes_back_to_the_framed_character() {
        // Catches a reset to where the viewer opened, which is inside or far from a character of another size, and a
        // turntable that at once turns the camera away again.
        let mut state = ViewerState::new(ENTITY);
        let framed = look_of(&state.frame(Aabb { min: Vec3::ZERO, max: Vec3::splat(9.0) }));
        let _ = state.on_canvas(CanvasEvent::Zoom { delta_steps: 3.0 });
        let _ = state.on_canvas(CanvasEvent::Pan { delta_x_pixels: 90.0, delta_y_pixels: 20.0 });
        state.toggle_turntable();
        let _ = state.advance(FRAME_NANOS);

        assert_eq!(look_of(&state.reset_camera()), framed);
        assert_eq!(state.camera_preset(), Some(CameraPreset::FrontThreeQuarter));
        assert_eq!(state.advance(FRAME_NANOS), None);
    }

    #[test]
    fn the_camera_follows_in_the_stages_time_and_turns_in_the_engines() {
        // Catches a camera that leaves a character behind once it is slowed, paused, or stepped, one that sends a look every
        // frame though nothing moves, and a turntable that stands with a paused stage.
        let mut state = ViewerState::new(ENTITY);
        let at = |state: &ViewerState| state.camera().target().z;
        assert_eq!(state.advance(FRAME_NANOS), None);

        let _ = state.set_locomotion_speed(2.0);
        for _ in 0..300 {
            assert!(state.advance(FRAME_NANOS).is_some());
        }
        // Five seconds at two metres a second, less what is lost coming up to it.
        assert!((at(&state) - (10.0 - 2.0 / 3.0)).abs() < 0.01, "{}", at(&state));

        let before = at(&state);
        let _ = state.set_speed(SpeedPreset::Half);
        let _ = state.advance(FRAME_NANOS);
        assert!((at(&state) - before - 1.0 / 60.0).abs() < 1.0e-4);

        let _ = state.toggle_pause();
        assert_eq!(state.advance(FRAME_NANOS), None);
        let before = at(&state);
        let _ = state.step();
        let _ = state.advance(FRAME_NANOS);
        assert!((at(&state) - before - 2.0 / 60.0).abs() < 1.0e-4);
        assert_eq!(state.advance(FRAME_NANOS), None);

        let yaw = |camera: &OrbitCamera| camera.yaw_radians();
        let before = yaw(state.camera());
        state.toggle_turntable();
        assert!(state.advance(FRAME_NANOS).is_some());
        assert!(yaw(state.camera()) > before);
    }

    #[test]
    fn the_camera_waits_with_a_suspended_stage() {
        // Catches a camera that leaves behind a character who stands on a stage nobody sees, a turntable that sends a look
        // each frame there, and a pause that is forgotten as the stage wakes.
        let mut state = ViewerState::new(ENTITY);
        let _ = state.set_locomotion_speed(2.0);
        state.toggle_turntable();
        let _ = state.advance(FRAME_NANOS);
        let before = *state.camera();

        assert_eq!(state.set_suspended(true), StageCommand::SetSuspended(true));
        assert_eq!(state.advance(FRAME_NANOS), None);
        assert_eq!(*state.camera(), before);
        let _ = state.toggle_pause();

        assert_eq!(state.set_suspended(false), StageCommand::SetSuspended(false));
        assert!(state.is_paused());
        assert!(state.advance(FRAME_NANOS).is_some());
        assert_eq!(state.camera().target(), before.target());
    }

    #[test]
    fn a_refused_size_leaves_the_picture_there_was() {
        // Catches a viewer that goes blank when one size of many is refused, and one that shows a stage that draws on a
        // window as if it were still waiting.
        let resized = Resize { size: SIZE };
        let mut state = ViewerState::new(ENTITY);
        assert_eq!(state.on_canvas(CanvasEvent::Resized(SIZE)), StageCommand::Resize(resized));
        assert_eq!(state.texture(), None);

        let mut blank = state.clone();
        blank.fitted(&Answered::Yes(Output::Renderer), Fitting { size: SIZE });
        assert_eq!(blank.picture(), StagePicture::Refused);

        let texture = TextureId::for_test(3);
        state.fitted(&Answered::Yes(Output::Texture(texture)), Fitting { size: SIZE });
        assert_eq!(state.picture(), StagePicture::Live { texture, size: SIZE });
        state.fitted(&Answered::Yes(Output::Renderer), Fitting { size: Size { width: 9000, height: 1 } });
        assert_eq!(state.picture(), StagePicture::Live { texture, size: SIZE });
    }

    #[test]
    fn a_refused_ground_is_not_shown_as_laid() {
        // Catches a button lit for ground that is not there, and one put out by a ground that a newer one took the place of.
        let laying = Laying { is_shown: true };
        let superseded = Answered::Yes(Grounded::Refused(GroundRefused::Superseded));
        let refused = [Answered::Yes(Grounded::Refused(GroundRefused::Renderer)), Answered::No(Unanswered::Ended)];
        let mut state = ViewerState::new(ENTITY);
        state.grounded(&Answered::Yes(Grounded::Set), laying);
        state.grounded(&superseded, laying);
        assert!(state.show_ground());
        for refused in refused {
            let mut state = state.clone();
            state.grounded(&refused, laying);
            assert!(!state.show_ground());
        }
    }

    #[test]
    fn an_outdated_file_is_told_from_one_of_another_kind() {
        // Catches a bundle with the wrong file in a slot said to need a rebuild, which would only make it again, and an
        // error that is not recognised once it names its file.
        let kind = Form::KEY;
        let outdated = EnvelopeError::Migrate(MigrateError::Missing { field: "skeleton" });
        let swapped = EnvelopeError::Inner(FrameError::WrongKind { expected: kind, found: RigSpec::KEY });
        let named = |error: AssetError| AssetStatus::from(&error.at(&text!("form.bin")));

        let status = named(AssetError::Slot(outdated));
        assert!(matches!(status, AssetStatus::OutdatedLayout { .. }), "{status:?}");
        assert_eq!(status.title(), "Rebuild from source");
        assert!(status.detail().contains("form.bin"));

        let another = AssetError::WrongKind { wanted: AssetKind::Character, given: AssetKind::Prop };
        for error in [another, AssetError::Slot(swapped)] {
            let status = named(error);
            assert!(matches!(status, AssetStatus::WrongKind { .. }), "{status:?}");
            assert_ne!(status.title(), "Rebuild from source");
        }
        for error in [AssetError::MissingFile, AssetError::NoManifest] {
            assert!(matches!(named(error), AssetStatus::MissingFile { .. }));
        }
        assert!(matches!(named(AssetError::Nested), AssetStatus::Error { .. }));
    }

    #[test]
    fn viewer_controls_modes_filter_opening_commands_and_chrome_visibility() {
        // Catches Terrain viewers overwriting authored terrain with synthetic studio floor or Static/Material viewers
        // sending character locomotion intents.
        use super::ViewerControls;

        let mut state = ViewerState::new(ENTITY);
        assert_eq!(state.controls(), ViewerControls::Character);
        assert!(ViewerControls::Character.shows_bottom_bar());
        assert!(ViewerControls::Static.shows_ground_toggle());
        assert!(!ViewerControls::Static.shows_locomotion());
        assert!(!ViewerControls::Terrain.shows_ground_toggle());
        assert!(ViewerControls::Terrain.shows_wind());
        assert!(!ViewerControls::Material.shows_bottom_bar());

        state.set_controls(ViewerControls::Terrain);
        let terrain_opening = state.opening();
        assert!(!terrain_opening.iter().any(|cmd| matches!(cmd, StageCommand::Ground { .. })));
        assert!(!terrain_opening.iter().any(|cmd| matches!(cmd, StageCommand::Direct(_))));

        state.set_controls(ViewerControls::Static);
        let static_opening = state.opening();
        assert!(static_opening.iter().any(|cmd| matches!(cmd, StageCommand::Ground { .. })));
        assert!(!static_opening.iter().any(|cmd| matches!(cmd, StageCommand::Direct(_))));
    }
}
