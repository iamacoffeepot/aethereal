//! Declarative offscreen environment testing (`test_screen`) plus shared ADR-0077 environment screen tool specs.

use crate::inspect::encode_report_json;
use aethereal_bloomery_effects::tools::{CallToolEnv as _, CallToolRequest};
use aethereal_bloomery_journal::{Blob, Seq};
use aethereal_bloomery_llm::{MediaRef, MediaResult, MediaType};
use aethereal_bloomery_program::{Env, FaultError, Sampled, program};
use aethereal_data::{ActorPath, FilePath, KindName, Plain, Str, text};
use aethereal_environments::{EnvironmentId, OverlayPersistence, SessionList};
use aethereal_math::Vec2;
use aethereal_render::Crop;
use aethereal_tools::{Done, ToolImage, ToolSpec};
use aethereal_ui::{ListScreens, PinName, SandboxAction, SandboxInputApplied, ScreenInspected};
use alloc::vec;
use alloc::vec::Vec;

/// Default offscreen environment viewport width in pixels when unspecified (`0`).
pub const DEFAULT_ENVIRONMENT_WIDTH_PIXELS: u32 = 1280;

/// Default offscreen environment viewport height in pixels when unspecified (`0`).
pub const DEFAULT_ENVIRONMENT_HEIGHT_PIXELS: u32 = 720;

/// Default UI scale factor for an offscreen environment when unspecified (`<= 0.0`).
pub const DEFAULT_ENVIRONMENT_SCALE: f32 = 1.0;

/// Optional-free pin name selection when opening a screen inside an isolated environment.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.env.pin_selection")]
pub enum EnvironmentPinSelection {
    /// Generates a default pin name (`env-<id>`).
    #[default]
    Default,
    /// Pins the screen under an explicit [`PinName`] (e.g. `fixture-review`, `fixture-queue`, `fixture-chat`).
    Named(PinName),
}

/// Optional-free subtree scope for `inspect_environment`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.env.inspect_focus")]
pub enum InspectFocus {
    /// Inspects the entire pinned screen.
    #[default]
    WholeScreen,
    /// Scopes inspection to the subtree rooted at this canonical `KeyPath`.
    Path(Str),
}

/// Optional-free downscale bound for `capture_environment_image`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.env.capture_longest")]
pub enum CaptureLongest {
    /// Encodes the framebuffer at native resolution.
    #[default]
    Native,
    /// Downscales proportionally so the longer side is at most this many pixels.
    MaxPixels(u32),
}

/// Optional-free screen actor path reported by `test_screen`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.env.screen_actor_ref")]
pub enum ScreenActorRef {
    /// No pinned actor path was resolved for the session.
    #[default]
    Unknown,
    /// Exact actor path of the pinned screen inside the child environment.
    Path(ActorPath),
}

/// Metadata describing an isolated offscreen screen environment opened via `open_screen_environment` or
/// `open_build_environment`.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "bloomery.env.screen_info")]
pub struct EnvironmentScreenInfo {
    /// Identifier of the live child-`Engine` environment session.
    pub id: EnvironmentId,
    /// Pin name assigned to the screen inside the child `Screens` board.
    pub name: PinName,
    /// Screen actor kind pinned inside the child environment.
    pub kind: KindName,
    /// Offscreen framebuffer width in pixels.
    pub width_pixels: u32,
    /// Offscreen framebuffer height in pixels.
    pub height_pixels: u32,
    /// UI logical scale factor.
    pub scale: f32,
    /// Whether the session runs an unpromoted candidate `.wasm` build without moving any live `Library` head.
    pub locked_blob: bool,
    /// Actor path of the pinned screen inside the child `Engine`.
    pub actor: ActorPath,
}

/// Opens an isolated child-`Engine` GPU environment running a published screen kind from live `Library` without
/// touching the live desktop window or live state.
#[derive(Debug, Clone, PartialEq, Plain, ToolSpec)]
#[kind(name = "bloomery.env.open_screen_environment")]
#[tool(
    name = "open_screen_environment",
    output = EnvironmentScreenInfo,
    doc = "Opens an isolated child-Engine offscreen environment running a published screen kind from live Library \
           without touching the live window or live state. Returns the EnvironmentId used by inspect_environment, \
           drive_environment_screen, capture_environment_image, and close_environment.",
)]
pub struct OpenScreenEnvironment {
    /// Published screen actor kind name (e.g. `bloomery.desk`, `bloomery.pong`).
    pub kind: KindName,
    /// Offscreen width in pixels (`0` defaults to 1280; range 1..=4096).
    pub width_pixels: u32,
    /// Offscreen height in pixels (`0` defaults to 720; range 1..=4096).
    pub height_pixels: u32,
    /// UI scale factor (`<= 0.0` defaults to 1.0).
    pub scale: f32,
    /// Pin name selection (`Default` or `Named(PinName)` such as `fixture-review`, `fixture-queue`, `fixture-chat`).
    pub name: EnvironmentPinSelection,
}

/// Opens an isolated child-`Engine` GPU environment running the unpromoted `.wasm` module produced by a completed Sabi
/// build without moving any live `Library` head.
#[derive(Debug, Clone, PartialEq, Plain, ToolSpec)]
#[kind(name = "bloomery.env.open_build_environment")]
#[tool(
    name = "open_build_environment",
    output = EnvironmentScreenInfo,
    doc = "Opens an isolated child-Engine offscreen environment from an unpromoted Sabi build's compiled .wasm \
           module without moving live Library heads or touching the live window.",
)]
pub struct OpenBuildEnvironment {
    /// Sabi build sequence number returned by `build` / `request_build`.
    pub build: u64,
    /// Actor kind name exported by that build's `.wasm` module (e.g. `bloomery.desk`, `bloomery.pong`).
    pub kind: KindName,
    /// Offscreen width in pixels (`0` defaults to 1280; range 1..=4096).
    pub width_pixels: u32,
    /// Offscreen height in pixels (`0` defaults to 720; range 1..=4096).
    pub height_pixels: u32,
    /// UI scale factor (`<= 0.0` defaults to 1.0).
    pub scale: f32,
    /// Pin name selection (`Default` or `Named(PinName)` such as `fixture-review`, `fixture-queue`, `fixture-chat`).
    pub name: EnvironmentPinSelection,
}

/// Inspects the pinned UI screen's laid-out widget tree and deterministic UX/layout audit findings inside an isolated
/// child-`Engine` environment.
#[derive(Debug, Clone, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "bloomery.env.inspect_environment")]
#[tool(
    name = "inspect_environment",
    output = ScreenInspected,
    doc = "Returns the laid-out widget tree (bounds, clip visibility, text, interactivity) and deterministic UX/layout \
           audit findings (viewport overflow, clipped content, overlapping/zero-size/small hit targets) for an \
           isolated child-Engine environment screen.",
)]
pub struct InspectEnvironment {
    /// Live environment identifier returned by `open_screen_environment` or `open_build_environment`.
    pub id: EnvironmentId,
    /// Whole screen or canonical `KeyPath` subtree scope.
    pub focus: InspectFocus,
    /// Whether to include non-interactive nodes in the snapshot.
    pub include_non_interactive: bool,
}

/// Dispatches a semantic or synthetic UI action (`SandboxAction`) directly into the pinned screen inside an isolated
/// child-`Engine` environment.
#[derive(Debug, Clone, PartialEq, Plain, ToolSpec)]
#[kind(name = "bloomery.env.drive_environment_screen")]
#[tool(
    name = "drive_environment_screen",
    output = SandboxInputApplied,
    doc = "Dispatches a semantic or synthetic UI action (`ClickPath`, `HoverPath`, `ClickLabel`, `ClickAt`, \
           `HoverAt`, `Drag`, `WheelAt`, `Key`, `TypeText`) directly into a pinned screen inside an isolated \
           child-Engine environment.",
)]
pub struct DriveEnvironmentScreen {
    /// Live environment identifier returned by `open_screen_environment` or `open_build_environment`.
    pub id: EnvironmentId,
    /// Semantic or synthetic pointer, scroll, or keyboard action to apply.
    pub action: SandboxAction,
}

/// Captures the offscreen GPU framebuffer of an isolated child-`Engine` environment as a PNG image attachment (with
/// optional pixel crop and longest-side downscaling).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "bloomery.env.capture_environment_image")]
#[tool(
    name = "capture_environment_image",
    output = ToolImage,
    doc = "Captures the live offscreen GPU texture of an isolated child-Engine environment as a PNG image with \
           optional crop and longest-side downscaling.",
)]
pub struct CaptureEnvironmentImage {
    /// Live environment identifier.
    pub id: EnvironmentId,
    /// Full frame or cropped pixel region.
    pub crop: Crop,
    /// Native resolution or maximum pixel length of the longer side.
    pub longest: CaptureLongest,
}

/// One stage control command dispatched to a `Stage` actor inside an isolated environment or live `StageBus`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.env.stage_command")]
pub enum EnvironmentStageCommand {
    /// Advances a `Stage` actor by `count` deterministic 1/60s frames.
    StepFrames(u32),
    /// Fires one project-declared `StageAction` by `action_id` on the stage actor.
    TriggerAction(Str),
}

/// Dispatches a `StagePlayback` or `StageControl` command to a stage actor running inside an isolated environment.
#[derive(Debug, Clone, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "bloomery.env.control_environment_stage")]
#[tool(
    name = "control_environment_stage",
    output = Done,
    doc = "Dispatches a StagePlayback (`StepFrames`) or StageControl (`TriggerAction`) command to a subscribed stage \
           actor inside an isolated child-Engine environment.",
)]
pub struct ControlEnvironmentStage {
    /// Live environment identifier.
    pub id: EnvironmentId,
    /// Exact actor path of the stage actor inside the child environment.
    pub actor: ActorPath,
    /// Stage command to deliver (`StepFrames` or `TriggerAction`).
    pub command: EnvironmentStageCommand,
}

/// Reads recent `Warn`/`Error`/fault log lines recorded for an actor inside an isolated child-`Engine` environment.
#[derive(Debug, Clone, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "bloomery.env.read_environment_logs")]
#[tool(
    name = "read_environment_logs",
    output = EnvironmentActorLogs,
    doc = "Reads recent warning, error, and fault log lines emitted by an actor inside an isolated child-Engine \
           environment.",
)]
pub struct ReadEnvironmentLogs {
    /// Live environment identifier.
    pub id: EnvironmentId,
    /// Exact actor path inside the child environment.
    pub actor: ActorPath,
    /// Maximum lines to return (`0` defaults to 20).
    pub most: u32,
}

/// Log lines returned by `read_environment_logs`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.env.actor_logs")]
pub struct EnvironmentActorLogs {
    /// Recent formatted warning/error/fault log lines.
    pub lines: Vec<Str>,
}

/// Closes an interactive environment session, releases its GPU texture, and optionally returns its file overlay diff.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "bloomery.env_tools.close_input")]
#[tool(
    name = "close_environment",
    output = ClosedEnvironmentOutput,
    doc = "Closes an interactive child-Engine environment session, releases its GPU texture, and optionally returns \
           its RAM file overlay diff.",
)]
pub struct CloseEnvironmentInput {
    /// Live environment identifier.
    pub id: EnvironmentId,
    /// Whether to discard overlay file writes or return them in the reply.
    pub persistence: OverlayPersistence,
}

/// One written overlay file returned by `close_environment`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.env_tools.overlay_file")]
pub struct ToolOverlayFile {
    /// Relative path written inside the environment's RAM overlay.
    pub path: FilePath,
    /// Raw file bytes written inside the overlay.
    pub bytes: Vec<u8>,
}

/// Plain-data output returned by `close_environment`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.env_tools.closed_output")]
pub struct ClosedEnvironmentOutput {
    /// Closed environment identifier.
    pub id: EnvironmentId,
    /// Files written inside the environment when `OverlayPersistence::ReturnDiff` was requested.
    pub written: Vec<ToolOverlayFile>,
    /// Files removed inside the environment when `OverlayPersistence::ReturnDiff` was requested.
    pub removed: Vec<FilePath>,
}

/// Lists all active interactive environment sessions.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "bloomery.env_tools.list_input")]
#[tool(
    name = "list_environments",
    output = SessionList,
    doc = "Lists all currently open interactive child-Engine environment sessions.",
)]
pub struct ListEnvironmentsInput;

/// Host tool input dispatching a stage command directly to a subscribed live stage actor by `ActorPath`.
#[derive(Debug, Clone, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "bloomery.env.control_stage_actor")]
#[tool(
    name = "control_stage_actor",
    output = Done,
    doc = "Dispatches a StagePlayback (`StepFrames`) or StageControl (`TriggerAction`) command directly to a \
           subscribed live stage actor on StageBus by ActorPath.",
)]
pub struct ControlStageActorTool {
    /// Exact actor path of the target live stage actor.
    pub actor: ActorPath,
    /// Stage command to deliver (`StepFrames` or `TriggerAction`).
    pub command: EnvironmentStageCommand,
}

/// Screen surface opened or reused by `test_screen`.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "bloomery.env.screen_test_target")]
pub enum ScreenTestTarget {
    /// Open an isolated offscreen environment locked to an unpromoted Sabi build's `.wasm` module.
    Build {
        /// Completed Sabi build sequence number (from `build`).
        build: Seq,
        /// Actor kind name exported by the build's `.wasm` module (e.g. `bloomery.pong`, `bloomery.desk`).
        kind: KindName,
        /// Offscreen viewport width in pixels (defaults to 1280; range 1..=4096).
        width: Option<u32>,
        /// Offscreen viewport height in pixels (defaults to 720; range 1..=4096).
        height: Option<u32>,
        /// Optional UI scale multiplier (defaults to 1.0).
        scale: Option<f32>,
        /// Optional pin name passed in `PinConfig` (e.g. `fixture-review`, `fixture-queue`).
        name: Option<PinName>,
    },
    /// Open an isolated offscreen environment running a published screen kind (or matching live board screen name).
    Live {
        /// Published actor kind (e.g. `bloomery.desk`) or live board pin name (e.g. `desk`).
        screen: Str,
        /// Offscreen viewport width in pixels (defaults to 1280; range 1..=4096).
        width: Option<u32>,
        /// Offscreen viewport height in pixels (defaults to 720; range 1..=4096).
        height: Option<u32>,
        /// Optional UI scale multiplier (defaults to 1.0).
        scale: Option<f32>,
        /// Optional pin name passed in `PinConfig`.
        name: Option<PinName>,
    },
    /// Reuse an existing open offscreen environment by numeric `environment_id` (from a prior `test_screen` with
    /// `keep_open: true`).
    Environment {
        /// Open offscreen environment identifier.
        environment_id: u64,
    },
}

/// Pointer target for `Click` or `Hover` steps in `test_screen`.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "bloomery.env.pointer_target")]
pub enum PointerTarget {
    /// Screen-pixel coordinates `(x, y)`.
    At { x: f32, y: f32 },
    /// Canonical widget `KeyPath` string (from `Inspect`).
    Path { path: Str },
    /// First visible interactive widget whose name or text label matches `text`.
    Label { text: Str },
}

/// One declarative step executed sequentially by `test_screen`.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "bloomery.env.screen_test_step")]
pub enum ScreenTestStep {
    /// Inspect the laid-out widget tree and deterministic layout/contrast audit findings.
    Inspect {
        /// Optional canonical `KeyPath` to scope the inspection subtree.
        focus_path: Option<Str>,
        /// Whether to include non-interactive nodes (defaults to `true`).
        include_non_interactive: Option<bool>,
    },
    /// Capture the offscreen GPU texture as a native multimodal PNG screenshot.
    Capture {
        /// Optional crop region in frame pixels.
        crop: Option<Crop>,
        /// Maximum pixel length of the PNG's longer side.
        longest: Option<u32>,
    },
    /// Click a target widget by coordinates, canonical `KeyPath`, or visible text label.
    Click { target: PointerTarget },
    /// Hover a target widget by coordinates, canonical `KeyPath`, or visible text label.
    Hover { target: PointerTarget },
    /// Drag the primary pointer from `(from_x, from_y)` to `(to_x, to_y)` in `steps` interpolated moves (default 4).
    Drag { from_x: f32, from_y: f32, to_x: f32, to_y: f32, steps: Option<u32> },
    /// Send a mouse wheel scroll delta at `(x, y)`.
    Scroll { x: f32, y: f32, delta_x: f32, delta_y: f32 },
    /// Type UTF-8 text into the currently focused widget.
    Type { text: Str },
    /// Press and release one keyboard key (`code` and `key` as W3C UI Events names).
    Key { code: Str, key: Str },
    /// Fire one project-declared `StageAction` by `action_id` on a `Stage` actor.
    StageAction { action_id: Str },
    /// Advance a `Stage` actor by `count` deterministic 1/60s frames.
    StepFrames { count: u32 },
}

/// Input of `test_screen`: declarative multi-step interactive offscreen environment runner.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "bloomery.env.test_screen_input")]
pub struct TestScreenInput {
    /// Screen surface to open in an isolated offscreen environment (or an existing open `Environment`).
    pub target: ScreenTestTarget,
    /// Ordered interaction, inspection, and capture steps to run sequentially.
    pub steps: Vec<ScreenTestStep>,
    /// Keep the environment open after returning (`false` by default — auto-closes to prevent GPU/VRAM leaks).
    pub keep_open: Option<bool>,
}

/// Outcome of one step inside `test_screen`.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "bloomery.env.screen_test_step_outcome")]
pub enum ScreenTestStepOutcome {
    /// Result of `ScreenTestStep::Inspect`.
    Inspected(ScreenInspected),
    /// Result of `ScreenTestStep::Capture` (PNG stored in `MediaResult::attachments[attachment_index]`).
    Captured { text: Str, attachment_index: u32 },
    /// Result of `Click`, `Hover`, `Drag`, `Scroll`, `Type`, or `Key`.
    InputApplied(SandboxInputApplied),
    /// Result of `StageAction` or `StepFrames`.
    StageControlled { command: Str, delivered: bool, detail: Str },
    /// Step failed with `detail` (environment still auto-closes cleanly when `keep_open` is false).
    StepError { detail: Str },
}

/// Structured report serialized as JSON in [`MediaResult::text`] by `test_screen`.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "bloomery.env.test_screen_report")]
pub struct TestScreenReport {
    /// Offscreen environment identifier used for this run.
    pub environment_id: EnvironmentId,
    /// Actor path of the pinned screen inside the child environment when known.
    pub actor: ScreenActorRef,
    /// Whether the environment was closed automatically on return.
    pub closed: bool,
    /// Per-step outcomes in execution order.
    pub steps: Vec<ScreenTestStepOutcome>,
    /// Any `Warn`/`Error` log lines emitted by the screen actor inside the child environment during the run.
    pub actor_logs: Vec<Str>,
}

/// Run a multi-step offscreen environment test in ONE call. `target` is a JSON object of one member, `Build` (a Sabi
/// build), `Live` (a screen kind or pin), or `Environment` (one kept open); ids are integers. `steps` is a JSON array
/// run in order: `Inspect`, `Capture` (PNG), `Click`, `Hover`, `Drag`, `Scroll`, `Type`, `Key`, `StageAction`,
/// `StepFrames`. A click or hover `target` is `Label`, `Path`, or `At`. Returns each step's outcome and the
/// environment screen's warning and error logs, and closes the environment unless `keep_open: true`. Examples:
/// `{"target":{"Build":{"build":1370,"kind":"bloomery.pong"}},"steps":[{"Inspect":{}},{"Capture":{}}]}`;
/// `{"target":{"Live":{"screen":"desk"}},"steps":[{"Click":{"target":{"Label":{"text":"Start"}}}}],"keep_open":true}`;
/// `{"target":{"Environment":{"environment_id":10}},"steps":[{"Type":{"text":"hi"}},{"Key":{"code":"Enter","key":"Enter"}}]}`.
#[program(name = "bloomery.env.test_screen", effects = CallToolRequest, as = TestScreenProgram)]
pub async fn test_screen(input: &TestScreenInput, env: &mut Env<_>) -> Result<MediaResult, FaultError> {
    let (id, actor) = open_or_locate_environment(&input.target, env).await?;
    let keep_open = input.keep_open.unwrap_or(false);

    let mut outcomes = Vec::with_capacity(input.steps.len());
    let mut attachments = Vec::new();
    for step in &input.steps {
        let outcome = execute_step(id, &actor, step, &mut attachments, env).await;
        outcomes.push(outcome);
    }

    let actor_logs = collect_environment_actor_logs(id, &actor, env).await;
    let closed = if keep_open {
        false
    } else {
        let close_req = CloseEnvironmentInput { id, persistence: OverlayPersistence::Discard };
        env.call_typed(&close_req).await.is_ok()
    };

    let report = TestScreenReport { environment_id: id, actor, closed, steps: outcomes, actor_logs };
    let text = encode_report_json(&report)?;
    Ok(MediaResult { text, attachments })
}

async fn open_or_locate_environment(
    target: &ScreenTestTarget,
    env: &mut Env<Sampled<(CallToolRequest,)>>,
) -> Result<(EnvironmentId, ScreenActorRef), FaultError> {
    match target {
        ScreenTestTarget::Build { build, kind, width, height, scale, name } => {
            let open = OpenBuildEnvironment {
                build: build.value(),
                kind: kind.clone(),
                width_pixels: width.unwrap_or(0),
                height_pixels: height.unwrap_or(0),
                scale: scale.unwrap_or(0.0),
                name: name.clone().map_or(EnvironmentPinSelection::Default, EnvironmentPinSelection::Named),
            };
            let info = env.call_typed(&open).await?;
            Ok((info.id, ScreenActorRef::Path(info.actor)))
        }
        ScreenTestTarget::Live { screen, width, height, scale, name } => {
            let kind = resolve_live_kind(screen, env).await?;
            let open = OpenScreenEnvironment {
                kind,
                width_pixels: width.unwrap_or(0),
                height_pixels: height.unwrap_or(0),
                scale: scale.unwrap_or(0.0),
                name: name.clone().map_or(EnvironmentPinSelection::Default, EnvironmentPinSelection::Named),
            };
            let info = env.call_typed(&open).await?;
            Ok((info.id, ScreenActorRef::Path(info.actor)))
        }
        ScreenTestTarget::Environment { environment_id } => {
            Ok((EnvironmentId(*environment_id), ScreenActorRef::Unknown))
        }
    }
}

async fn resolve_live_kind(screen: &Str, env: &mut Env<Sampled<(CallToolRequest,)>>) -> Result<KindName, FaultError> {
    let trimmed = screen.as_str().trim();
    let listed = env.call_typed(&ListScreens).await.ok();
    if let Some(found) =
        listed.and_then(|list| list.screens.into_iter().find(|item| item.name.key().as_str() == trimmed))
    {
        return Ok(found.kind);
    }

    KindName::parse(trimmed)
        .ok_or_else(|| FaultError::new(text!("unknown live screen or invalid kind name: {trimmed}")))
}

async fn execute_step(
    id: EnvironmentId,
    actor: &ScreenActorRef,
    step: &ScreenTestStep,
    attachments: &mut Vec<MediaRef>,
    env: &mut Env<Sampled<(CallToolRequest,)>>,
) -> ScreenTestStepOutcome {
    match step {
        ScreenTestStep::Inspect { focus_path, include_non_interactive } => {
            let req = InspectEnvironment {
                id,
                focus: focus_path.clone().map_or(InspectFocus::WholeScreen, InspectFocus::Path),
                include_non_interactive: include_non_interactive.unwrap_or(true),
            };
            match env.call_typed(&req).await {
                Ok(inspected) => ScreenTestStepOutcome::Inspected(inspected),
                Err(error) => ScreenTestStepOutcome::StepError { detail: text!("{error}") },
            }
        }
        ScreenTestStep::Capture { crop, longest } => {
            let req = CaptureEnvironmentImage {
                id,
                crop: crop.unwrap_or(Crop::Whole),
                longest: longest.map_or(CaptureLongest::Native, CaptureLongest::MaxPixels),
            };
            match env.call_typed(&req).await {
                Ok(image) => match env.stage(&Blob(image.png)) {
                    Ok(data) => {
                        let attachment_index = u32::try_from(attachments.len()).unwrap_or(u32::MAX);
                        attachments.push(MediaRef { media_type: MediaType::ImagePng, data });
                        ScreenTestStepOutcome::Captured { text: image.text, attachment_index }
                    }
                    Err(error) => ScreenTestStepOutcome::StepError { detail: text!("{error}") },
                },
                Err(error) => ScreenTestStepOutcome::StepError { detail: text!("{error}") },
            }
        }
        ScreenTestStep::Click { target } => {
            let action = match target {
                PointerTarget::At { x, y } => SandboxAction::ClickAt { at: Vec2::new(*x, *y) },
                PointerTarget::Path { path } => SandboxAction::ClickPath { path: path.clone() },
                PointerTarget::Label { text } => SandboxAction::ClickLabel { text: text.clone() },
            };
            drive_step(id, action, env).await
        }
        ScreenTestStep::Hover { target } => {
            let action = match target {
                PointerTarget::At { x, y } => SandboxAction::HoverAt { at: Vec2::new(*x, *y) },
                PointerTarget::Path { path } => SandboxAction::HoverPath { path: path.clone() },
                PointerTarget::Label { text } => SandboxAction::HoverLabel { text: text.clone() },
            };
            drive_step(id, action, env).await
        }
        ScreenTestStep::Drag { from_x, from_y, to_x, to_y, steps } => {
            let action =
                SandboxAction::Drag { from: Vec2::new(*from_x, *from_y), to: Vec2::new(*to_x, *to_y), steps: *steps };
            drive_step(id, action, env).await
        }
        ScreenTestStep::Scroll { x, y, delta_x, delta_y } => {
            let action = SandboxAction::WheelAt { at: Vec2::new(*x, *y), delta: Vec2::new(*delta_x, *delta_y) };
            drive_step(id, action, env).await
        }
        ScreenTestStep::Type { text } => drive_step(id, SandboxAction::TypeText { text: text.clone() }, env).await,
        ScreenTestStep::Key { code, key } => {
            drive_step(id, SandboxAction::Key { code: code.clone(), key: key.clone() }, env).await
        }
        ScreenTestStep::StageAction { action_id } => {
            let command = EnvironmentStageCommand::TriggerAction(action_id.clone());
            control_stage_step(id, actor, text!("StageAction({action_id})"), command, env).await
        }
        ScreenTestStep::StepFrames { count } => {
            let command = EnvironmentStageCommand::StepFrames(*count);
            control_stage_step(id, actor, text!("StepFrames({count})"), command, env).await
        }
    }
}

async fn drive_step(
    id: EnvironmentId,
    action: SandboxAction,
    env: &mut Env<Sampled<(CallToolRequest,)>>,
) -> ScreenTestStepOutcome {
    let req = DriveEnvironmentScreen { id, action };
    match env.call_typed(&req).await {
        Ok(applied) => ScreenTestStepOutcome::InputApplied(applied),
        Err(error) => ScreenTestStepOutcome::StepError { detail: text!("{error}") },
    }
}

async fn control_stage_step(
    id: EnvironmentId,
    actor: &ScreenActorRef,
    label: Str,
    command: EnvironmentStageCommand,
    env: &mut Env<Sampled<(CallToolRequest,)>>,
) -> ScreenTestStepOutcome {
    let ScreenActorRef::Path(actor_path) = actor else {
        return ScreenTestStepOutcome::StageControlled {
            command: label,
            delivered: false,
            detail: Str::from_static("environment actor path is unknown"),
        };
    };

    let req = ControlEnvironmentStage { id, actor: actor_path.clone(), command };
    match env.call_typed(&req).await {
        Ok(_) => ScreenTestStepOutcome::StageControlled { command: label, delivered: true, detail: Str::empty() },
        Err(error) => {
            ScreenTestStepOutcome::StageControlled { command: label, delivered: false, detail: text!("{error}") }
        }
    }
}

async fn collect_environment_actor_logs(
    id: EnvironmentId,
    actor: &ScreenActorRef,
    env: &mut Env<Sampled<(CallToolRequest,)>>,
) -> Vec<Str> {
    let ScreenActorRef::Path(actor_path) = actor else {
        return Vec::new();
    };
    let req = ReadEnvironmentLogs { id, actor: actor_path.clone(), most: 20 };
    env.call_typed(&req).await.map_or_else(|_| Vec::new(), |logs| logs.lines)
}

/// Opens an isolated child-`Engine` environment running a completed Sabi build's locked `.wasm` (used by swarm fences).
#[program(
    name = "bloomery.env.open_build_environment",
    effects = CallToolRequest,
    doc = OpenBuildEnvironment::DOC,
    as = OpenBuildEnvironmentProgram,
)]
pub async fn open_build_environment(
    input: &OpenBuildEnvironment,
    env: &mut Env<_>,
) -> Result<EnvironmentScreenInfo, FaultError> {
    Ok(env.call_typed(input).await?)
}

/// Inspects an isolated child-`Engine` environment's widget tree and audit findings (used by swarm fences).
#[program(
    name = "bloomery.env.inspect_environment",
    effects = CallToolRequest,
    doc = InspectEnvironment::DOC,
    as = InspectEnvironmentProgram,
)]
pub async fn inspect_environment(
    input: &InspectEnvironment,
    env: &mut Env<_>,
) -> Result<<InspectEnvironment as ToolSpec>::Output, FaultError> {
    Ok(env.call_typed(input).await?)
}

/// Captures an isolated child-`Engine` environment's rendered GPU texture as a PNG [`MediaResult`] (used by swarm fences).
#[program(
    name = "bloomery.env.capture_environment",
    effects = CallToolRequest,
    doc = CaptureEnvironmentImage::DOC,
    as = CaptureEnvironmentProgram,
)]
pub async fn capture_environment(input: &CaptureEnvironmentImage, env: &mut Env<_>) -> Result<MediaResult, FaultError> {
    let image = env.call_typed(input).await?;
    let data = env.stage(&Blob(image.png))?;

    Ok(MediaResult { text: image.text, attachments: vec![MediaRef { media_type: MediaType::ImagePng, data }] })
}
