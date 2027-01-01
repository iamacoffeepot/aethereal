//! Plain typed protocol for isolated UI Environments (Bloomery ADR-0002).
//!
//! Built with no feature flag so `wasm32` guest crates can name [`EnvId`], [`EnvInfo`], [`AgentDriveTelemetry`], and
//! [`EnvironmentsControl`] without pulling in host-only dependencies.

use crate::{InspectScreen, PinLayer, PinName, SandboxInput, SandboxInputApplied, ScreenInspected};
use aethereal_actor::{Bytes, protocol};
use aethereal_data::{Bound, Key, KindName, Plain, Str};
use aethereal_math::Vec2;
use aethereal_render::Crop;
use aethereal_render::frame::FrameId;
use aethereal_render::texture::TextureId;
use core::fmt;

/// Default offscreen Environment viewport width in physical pixels.
pub const DEFAULT_ENV_WIDTH_PIXELS: u32 = 1280;

/// Default offscreen Environment viewport height in physical pixels.
pub const DEFAULT_ENV_HEIGHT_PIXELS: u32 = 720;

/// Default UI scale factor for an offscreen Environment.
pub const DEFAULT_ENV_SCALE: f32 = 1.0;

/// Maximum offscreen Environment texture dimension on either axis, in physical pixels.
pub const MAX_ENV_DIMENSION_PIXELS: u32 = 4096;

/// Default maximum number of concurrent active offscreen Environments permitted by `Environments`.
pub const DEFAULT_MAX_ENVS: u32 = 4;

/// Typed identifier for one ephemeral Branch Environment.
#[derive(Debug, Clone, Copy, Hash, Plain, Key)]
#[kind(name = "aether.ui.env_branch_id")]
pub struct EnvBranchId(pub u64);

impl EnvBranchId {
    /// Creates an [`EnvBranchId`] from its raw numeric identifier.
    #[must_use]
    pub const fn new(raw: u64) -> Self {
        Self(raw)
    }

    /// Returns the raw numeric identifier.
    #[must_use]
    pub const fn raw(self) -> u64 {
        self.0
    }
}

impl fmt::Display for EnvBranchId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// Identifies either the live permanent Production Environment or an isolated ephemeral Branch Environment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Plain)]
#[kind(name = "aether.ui.env_id")]
pub enum EnvId {
    /// The single permanent production Environment backed by the durable journal and live heads.
    Production,
    /// An isolated ephemeral Environment layered over deployed heads with candidate module overrides.
    Branch(EnvBranchId),
}

impl EnvId {
    /// Returns `true` when this identifier refers to [`EnvId::Production`].
    #[must_use]
    pub const fn is_production(self) -> bool {
        matches!(self, Self::Production)
    }

    /// Returns the [`EnvBranchId`] when this identifier is a Branch Environment.
    #[must_use]
    pub const fn branch_id(self) -> Option<EnvBranchId> {
        match self {
            Self::Production => None,
            Self::Branch(id) => Some(id),
        }
    }
}

/// How a Branch Environment initializes its ephemeral RAM-only state bus.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash, Plain)]
#[kind(name = "aether.ui.seed_mode")]
pub enum SeedMode {
    /// Fork read-only from current Production state without mutating the durable journal.
    #[default]
    CopyOnWrite,
    /// Start from a deterministic clean/empty fixture state.
    Clean,
}

/// Current viewer/agent activity state for an Environment, enabling lazy GPU frame ticking.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash, Plain)]
#[kind(name = "aether.ui.env_activity")]
pub enum EnvActivity {
    /// No human viewer or active agent; its offscreen GPU frame may be paused to save frame budget.
    #[default]
    Idle,
    /// An automated agent is actively driving or verifying this Environment.
    AgentDriving,
    /// A human is observing this Environment live without sending direct pointer/key input.
    UserViewing,
    /// A human is actively interacting with this Environment.
    UserInteracting,
}

impl EnvActivity {
    /// Whether this activity mode pauses continuous offscreen GPU rendering.
    #[must_use]
    pub const fn is_gpu_paused(self) -> bool {
        matches!(self, Self::Idle)
    }

    /// Whether an agent or user is actively viewing or driving this Environment.
    #[must_use]
    pub const fn is_active(self) -> bool {
        !self.is_gpu_paused()
    }
}

/// Ghost-cursor and action telemetry recorded whenever synthetic input drives an Environment.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "aether.ui.agent_drive_telemetry")]
pub struct AgentDriveTelemetry {
    pub pointer: Option<Vec2>,
    pub action_label: Str,
    pub pressed: bool,
    pub updated_millis: u64,
}

/// Specification for one screen pinned inside an Environment's 3-layer board.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.env_pin_spec")]
pub struct EnvPinSpec {
    pub name: PinName,
    pub kind: KindName,
    pub layer: PinLayer,
}

/// One candidate module override staged for a specific [`KindName`] inside a Branch Environment.
#[derive(Debug, Bound)]
#[kind(name = "aether.ui.env_overlay_entry")]
pub struct EnvOverlayEntry {
    pub kind: KindName,
    pub module_bytes: Bytes,
}

/// Where an Environment spawns a guest screen's module bytes from.
#[derive(Debug, Bound)]
#[kind(name = "aether.ui.env_module_origin")]
pub enum ModuleOrigin {
    /// Spawn from `Library`'s current published live head for the kind.
    Head,
    /// Spawn locked to this staged candidate `.wasm` blob without touching live heads.
    Locked(Bytes),
}

/// Snapshot describing one live Environment, its offscreen GPU handles, pinned screens, overlays, and drive telemetry.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "aether.ui.env_info")]
pub struct EnvInfo {
    pub id: EnvId,
    pub label: Str,
    pub branch: Str,
    pub seed: SeedMode,
    pub activity: EnvActivity,
    pub width_pixels: u32,
    pub height_pixels: u32,
    pub scale: f32,
    pub texture: Option<TextureId>,
    pub frame: Option<FrameId>,
    pub pins: Vec<EnvPinSpec>,
    pub overlay_kinds: Vec<KindName>,
    pub telemetry: Option<AgentDriveTelemetry>,
}

/// Opens a new isolated offscreen Branch Environment with its own `Frame::Texture` and initial pinned screens.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "aether.ui.open_env")]
pub struct OpenEnv {
    pub branch_id: EnvBranchId,
    pub label: Str,
    pub branch: Str,
    pub seed: SeedMode,
    pub width_pixels: u32,
    pub height_pixels: u32,
    pub scale: f32,
    pub initial_pins: Vec<EnvPinSpec>,
}

/// Stages an unpromoted `.wasm` module override for `kind` onto one Branch Environment via `Library::StageBytes`,
/// hot-reloading any currently pinned screens of `kind` inside that Environment alone.
#[derive(Debug, Bound)]
#[kind(name = "aether.ui.stage_env_overlay")]
pub struct StageEnvOverlay {
    pub id: EnvId,
    pub kind: KindName,
    pub wasm_bytes: Bytes,
}

/// Pins a screen onto one Branch Environment's 3-layer board.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.pin_env_screen")]
pub struct PinEnvScreen {
    pub id: EnvId,
    pub pin: EnvPinSpec,
}

/// Unpins a named screen from one Branch Environment's board.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.unpin_env_screen")]
pub struct UnpinEnvScreen {
    pub id: EnvId,
    pub name: PinName,
}

/// Resizes one Branch Environment's offscreen viewport and UI scale.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "aether.ui.resize_env")]
pub struct ResizeEnv {
    pub id: EnvId,
    pub width_pixels: u32,
    pub height_pixels: u32,
    pub scale: f32,
}

/// Updates one Branch Environment's activity mode, pausing or resuming its offscreen GPU frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.set_env_activity")]
pub struct SetEnvActivity {
    pub id: EnvId,
    pub activity: EnvActivity,
}

/// Inspects a named pinned screen inside one Branch Environment.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.inspect_env")]
pub struct InspectEnv {
    pub id: EnvId,
    pub pin: PinName,
    pub request: InspectScreen,
}

/// Drives synthetic input into a named pinned screen inside one Branch Environment and records [`AgentDriveTelemetry`].
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "aether.ui.drive_env")]
pub struct DriveEnv {
    pub id: EnvId,
    pub pin: PinName,
    pub action_label: Str,
    pub input: SandboxInput,
}

/// Captures one Branch Environment's offscreen GPU texture as a PNG image.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.capture_env")]
pub struct CaptureEnv {
    pub id: EnvId,
    pub crop: Option<Crop>,
    pub longest: Option<u32>,
}

/// Lists all live offscreen Branch Environments and the active VRAM slot cap.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.list_envs")]
pub struct ListEnvs;

/// Closes one Branch Environment, unpinning its screens and releasing its offscreen GPU frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.close_env")]
pub struct CloseEnv {
    pub id: EnvId,
}

/// Lifecycle reply from `Environments` for open, pin, unpin, resize, activity, and close calls.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "aether.ui.env_reply")]
pub enum EnvReply {
    Opened(EnvInfo),
    Updated(EnvInfo),
    Closed,
    Refused(Str),
}

/// Reply to [`StageEnvOverlay`].
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "aether.ui.env_overlay_reply")]
pub enum EnvOverlayReply {
    Staged { info: Box<EnvInfo>, reloaded_pins: Vec<PinName> },
    Refused(Str),
}

/// Reply to [`InspectEnv`].
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "aether.ui.env_inspect_reply")]
pub enum EnvInspectReply {
    Inspected(ScreenInspected),
    Refused(Str),
}

/// Reply to [`DriveEnv`].
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "aether.ui.env_drive_reply")]
pub enum EnvDriveReply {
    Applied { applied: SandboxInputApplied, telemetry: AgentDriveTelemetry },
    Refused(Str),
}

/// Reply to [`CaptureEnv`].
#[derive(Debug, Bound)]
#[kind(name = "aether.ui.env_capture_reply")]
pub enum EnvCaptureReply {
    Image { text: Str, png: Bytes },
    Refused(Str),
}

/// Reply to [`ListEnvs`].
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "aether.ui.env_list")]
pub struct EnvList {
    pub envs: Vec<EnvInfo>,
    pub max_envs: u32,
}

/// Protocol spoken by the `Environments` supervisor actor.
#[protocol(
    OpenEnv(answers = EnvReply),
    StageEnvOverlay(answers = EnvOverlayReply),
    PinEnvScreen(answers = EnvReply),
    UnpinEnvScreen(answers = EnvReply),
    ResizeEnv(answers = EnvReply),
    SetEnvActivity(answers = EnvReply),
    InspectEnv(answers = EnvInspectReply),
    DriveEnv(answers = EnvDriveReply),
    CaptureEnv(answers = EnvCaptureReply),
    ListEnvs(answers = EnvList),
    CloseEnv(answers = EnvReply),
)]
pub struct EnvironmentsControl;
