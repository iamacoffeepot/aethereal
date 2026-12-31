//! Declarative offscreen UI sandbox testing (`test_screen`) plus swarm-fenced offscreen sandbox primitives.

use crate::inspect::encode_report_json;
use aethereal_bloomery_effects::tools::{CallToolEnv as _, CallToolRequest};
use aethereal_bloomery_journal::{Blob, Seq};
use aethereal_bloomery_llm::{MediaRef, MediaResult, MediaType};
use aethereal_bloomery_program::{Env, FaultError, Program, ProgramName, Sampled};
use aethereal_data::{ActorPath, KindName, Plain, Str, text};
use aethereal_math::Vec2;
use aethereal_render::Crop;
use aethereal_tools::{Done, LogLevel, ReadLog, ToolSpec};
use aethereal_ui::{
    CaptureUiSandbox, CloseUiSandbox, DriveUiSandbox, InspectUiSandbox, ListScreens, ListUiSandboxes, OpenUiSandbox,
    PinName, SandboxAction, SandboxInfo, SandboxInputApplied, ScreenInspected,
};
use alloc::vec;
use alloc::vec::Vec;

/// Opens an isolated offscreen UI sandbox running the unpromoted `.wasm` module produced by a completed Sabi build,
/// locked to that exact module blob without moving any live `Library` head.
#[derive(Debug, Clone, PartialEq, Plain, ToolSpec)]
#[kind(name = "bloomery.open_build_ui_sandbox")]
#[tool(
    output = SandboxInfo,
    doc = "Opens an isolated offscreen UI sandbox from an unpromoted Sabi build's compiled \
           .wasm                                module without moving live Library heads or touching the live window.",
)]
pub struct OpenBuildUiSandbox {
    /// Sabi build sequence number returned by `submit_patch` / `request_build`.
    #[flag(position)]
    pub build: u64,
    /// Actor kind name exported by that build's `.wasm` module (e.g. `bloomery.desk`, `bloomery.pong`).
    #[flag(position)]
    pub kind: KindName,
    /// Offscreen texture width in pixels (defaults to 1280; range 1..=4096).
    #[flag(short = 'w')]
    pub width: Option<u32>,
    /// Offscreen texture height in pixels (defaults to 720; range 1..=4096).
    #[flag(short = 'h')]
    pub height: Option<u32>,
    /// UI scale multiplier (defaults to 1.0).
    #[flag(short = 's')]
    pub scale: Option<f32>,
    /// Optional pin name (`fixture-review`, `fixture-queue`, `fixture-chat`, or a custom key name).
    #[flag(short = 'n')]
    pub name: Option<PinName>,
}

/// One stage control command dispatched to a sandboxed or live `StageActor` via `control_stage_actor`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.sandbox.stage_command")]
pub enum SandboxStageCommand {
    /// Advances a `Stage` actor by `count` deterministic 1/60s frames.
    StepFrames(u32),
    /// Fires one project-declared `StageAction` by `action_id` on the stage actor.
    TriggerAction(Str),
}

/// Host tool input dispatching a stage command directly to a subscribed stage actor by `ActorPath`.
#[derive(Debug, Clone, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "bloomery.sandbox.control_stage_actor")]
#[tool(
    name = "control_stage_actor",
    output = Done,
    doc = "Dispatches a StagePlayback (`StepFrames`) or StageControl (`TriggerAction`) command directly to \
           a                                subscribed stage actor by ActorPath (used internally by `test_screen`).",
)]
pub struct ControlStageActorTool {
    /// Exact actor path of the target stage actor (from `SandboxInfo::actor`).
    pub actor: ActorPath,
    /// Stage command to deliver (`StepFrames` or `TriggerAction`).
    pub command: SandboxStageCommand,
}

/// Screen surface opened or reused by `test_screen`.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "bloomery.sandbox.screen_test_target")]
pub enum ScreenTestTarget {
    /// Open an isolated offscreen sandbox locked to an unpromoted Sabi build's `.wasm` module.
    Build {
        /// Completed Sabi build sequence number (from `submit_patch`).
        build: Seq,
        /// Actor kind name exported by the build's `.wasm` module (e.g. `bloomery.pong`, `bloomery.desk`).
        kind: KindName,
        /// Offscreen texture width in pixels (defaults to 1280; range 1..=4096).
        width: Option<u32>,
        /// Offscreen texture height in pixels (defaults to 720; range 1..=4096).
        height: Option<u32>,
        /// Optional UI scale multiplier (defaults to 1.0).
        scale: Option<f32>,
        /// Optional pin name passed in `PinConfig` (e.g. `fixture-review`, `fixture-queue`).
        name: Option<PinName>,
    },
    /// Open an isolated offscreen sandbox running a published screen kind (or matching live board screen name).
    Live {
        /// Published actor kind (e.g. `bloomery.desk`) or live board pin name (e.g. `desk`).
        screen: Str,
        /// Offscreen texture width in pixels (defaults to 1280; range 1..=4096).
        width: Option<u32>,
        /// Offscreen texture height in pixels (defaults to 720; range 1..=4096).
        height: Option<u32>,
        /// Optional UI scale multiplier (defaults to 1.0).
        scale: Option<f32>,
        /// Optional pin name passed in `PinConfig`.
        name: Option<PinName>,
    },
    /// Reuse an existing open offscreen sandbox by numeric `sandbox_id` (from a prior `test_screen` with `keep_open: true`).
    Sandbox {
        /// Open offscreen sandbox identifier.
        sandbox_id: u64,
    },
}

/// Pointer target for `Click` or `Hover` steps in `test_screen`.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "bloomery.sandbox.pointer_target")]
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
#[kind(name = "bloomery.sandbox.screen_test_step")]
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

/// Input of `test_screen`: declarative multi-step interactive offscreen sandbox runner.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "bloomery.sandbox.test_screen_input")]
pub struct TestScreenInput {
    /// Screen surface to open in an offscreen sandbox (or an existing open `Sandbox`).
    pub target: ScreenTestTarget,
    /// Ordered interaction, inspection, and capture steps to run sequentially.
    pub steps: Vec<ScreenTestStep>,
    /// Keep the sandbox open after returning (`false` by default — auto-closes to prevent GPU/VRAM leaks).
    pub keep_open: Option<bool>,
}

/// Outcome of one step inside `test_screen`.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "bloomery.sandbox.screen_test_step_outcome")]
pub enum ScreenTestStepOutcome {
    /// Result of `ScreenTestStep::Inspect`.
    Inspected(ScreenInspected),
    /// Result of `ScreenTestStep::Capture` (PNG stored in `MediaResult::attachments[attachment_index]`).
    Captured { text: Str, attachment_index: u32 },
    /// Result of `Click`, `Hover`, `Drag`, `Scroll`, `Type`, or `Key`.
    InputApplied(SandboxInputApplied),
    /// Result of `StageAction` or `StepFrames`.
    StageControlled { command: Str, delivered: bool, detail: Option<Str> },
    /// Step failed with `detail` (sandbox still auto-closes cleanly when `keep_open` is false).
    StepError { detail: Str },
}

/// Structured report serialized as JSON in [`MediaResult::text`] by `test_screen`.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "bloomery.sandbox.test_screen_report")]
pub struct TestScreenReport {
    /// Offscreen sandbox identifier used for this run.
    pub sandbox_id: u64,
    /// Actor path of the sandboxed screen when known.
    pub actor: Option<ActorPath>,
    /// Whether the sandbox was closed automatically on return.
    pub closed: bool,
    /// Per-step outcomes in execution order.
    pub steps: Vec<ScreenTestStepOutcome>,
    /// Any `Warn`/`Error` log lines emitted by the sandboxed screen actor during the run.
    pub actor_logs: Vec<Str>,
}

/// Declarative multi-step offscreen sandbox test runner (`test_screen`) replacing all 7 `*_ui_sandbox` tools.
#[derive(Debug, Clone, Copy, Default)]
pub struct TestScreenProgram;

impl Program for TestScreenProgram {
    const NAME: ProgramName = ProgramName::new("bloomery.sandbox.test_screen");
    const DOC: &'static str = "Run a multi-step offscreen sandbox test in ONE call. `target` is a JSON object of one \
                               member, `Build` (a Sabi build), `Live` (a screen kind or pin), or `Sandbox` (one kept \
                               open); ids are integers. `steps` is a JSON array run in order: `Inspect`, `Capture` \
                               (PNG), `Click`, `Hover`, `Drag`, `Scroll`, `Type`, `Key`, `StageAction`, `StepFrames`. \
                               A click or hover `target` is `Label`, `Path`, or `At`. Returns each step's outcome and \
                               the sandbox's warning and error logs, and closes the sandbox unless `keep_open: true`. \
                               Examples: \
                               `{\"target\":{\"Build\":{\"build\":1370,\"kind\":\"bloomery.pong\"}},\"steps\":[{\"Inspect\":{}},{\"Capture\":{}}]}`; \
                               `{\"target\":{\"Live\":{\"screen\":\"desk\"}},\"steps\":[{\"Click\":{\"target\":{\"Label\":{\"text\":\"Start\"}}}}],\"keep_open\":true}`; \
                               `{\"target\":{\"Sandbox\":{\"sandbox_id\":10}},\"steps\":[{\"Type\":{\"text\":\"hi\"}},{\"Key\":{\"code\":\"Enter\",\"key\":\"Enter\"}}]}`.";

    type Mode = Sampled<(CallToolRequest,)>;
    type Input = TestScreenInput;
    type Result = MediaResult;

    async fn run(&self, input: &TestScreenInput, env: &mut Env<Self::Mode>) -> Result<MediaResult, FaultError> {
        let (sandbox_id, actor) = open_or_locate_sandbox(&input.target, env).await?;
        let keep_open = input.keep_open.unwrap_or(false);

        let mut outcomes = Vec::with_capacity(input.steps.len());
        let mut attachments = Vec::new();
        for step in &input.steps {
            let outcome = execute_step(sandbox_id, actor.as_ref(), step, &mut attachments, env).await;
            outcomes.push(outcome);
        }

        let actor_logs = collect_sandbox_actor_logs(actor.as_ref(), env).await;
        let closed = if keep_open {
            false
        } else {
            let close_req = CloseUiSandbox { sandbox_id };
            env.call_typed(&close_req).await.is_ok()
        };

        let report = TestScreenReport { sandbox_id, actor, closed, steps: outcomes, actor_logs };
        let text = encode_report_json(&report)?;
        Ok(MediaResult { text, attachments })
    }
}

async fn open_or_locate_sandbox(
    target: &ScreenTestTarget,
    env: &mut Env<Sampled<(CallToolRequest,)>>,
) -> Result<(u64, Option<ActorPath>), FaultError> {
    match target {
        ScreenTestTarget::Build { build, kind, width, height, scale, name } => {
            let open = OpenBuildUiSandbox {
                build: build.value(),
                kind: kind.clone(),
                width: *width,
                height: *height,
                scale: *scale,
                name: name.clone(),
            };
            let info = env.call_typed(&open).await?;
            Ok((info.sandbox_id, Some(info.actor)))
        }
        ScreenTestTarget::Live { screen, width, height, scale, name } => {
            let kind = resolve_live_kind(screen, env).await?;
            let open = OpenUiSandbox { kind, width: *width, height: *height, scale: *scale, name: name.clone() };
            let info = env.call_typed(&open).await?;
            Ok((info.sandbox_id, Some(info.actor)))
        }
        ScreenTestTarget::Sandbox { sandbox_id } => {
            let actor = env
                .call_typed(&ListUiSandboxes)
                .await
                .ok()
                .and_then(|listed| listed.sandboxes.into_iter().find(|s| s.sandbox_id == *sandbox_id))
                .map(|info| info.actor);
            Ok((*sandbox_id, actor))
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
    sandbox_id: u64,
    actor: Option<&ActorPath>,
    step: &ScreenTestStep,
    attachments: &mut Vec<MediaRef>,
    env: &mut Env<Sampled<(CallToolRequest,)>>,
) -> ScreenTestStepOutcome {
    match step {
        ScreenTestStep::Inspect { focus_path, include_non_interactive } => {
            let req = InspectUiSandbox {
                sandbox_id,
                focus_path: focus_path.clone(),
                include_non_interactive: *include_non_interactive,
            };
            match env.call_typed(&req).await {
                Ok(inspected) => ScreenTestStepOutcome::Inspected(inspected),
                Err(error) => ScreenTestStepOutcome::StepError { detail: text!("{error}") },
            }
        }
        ScreenTestStep::Capture { crop, longest } => {
            let req = CaptureUiSandbox { sandbox_id, crop: *crop, longest: *longest };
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
            drive_step(sandbox_id, action, env).await
        }
        ScreenTestStep::Hover { target } => {
            let action = match target {
                PointerTarget::At { x, y } => SandboxAction::HoverAt { at: Vec2::new(*x, *y) },
                PointerTarget::Path { path } => SandboxAction::HoverPath { path: path.clone() },
                PointerTarget::Label { text } => SandboxAction::HoverLabel { text: text.clone() },
            };
            drive_step(sandbox_id, action, env).await
        }
        ScreenTestStep::Drag { from_x, from_y, to_x, to_y, steps } => {
            let action =
                SandboxAction::Drag { from: Vec2::new(*from_x, *from_y), to: Vec2::new(*to_x, *to_y), steps: *steps };
            drive_step(sandbox_id, action, env).await
        }
        ScreenTestStep::Scroll { x, y, delta_x, delta_y } => {
            let action = SandboxAction::WheelAt { at: Vec2::new(*x, *y), delta: Vec2::new(*delta_x, *delta_y) };
            drive_step(sandbox_id, action, env).await
        }
        ScreenTestStep::Type { text } => {
            drive_step(sandbox_id, SandboxAction::TypeText { text: text.clone() }, env).await
        }
        ScreenTestStep::Key { code, key } => {
            drive_step(sandbox_id, SandboxAction::Key { code: code.clone(), key: key.clone() }, env).await
        }
        ScreenTestStep::StageAction { action_id } => {
            let command = SandboxStageCommand::TriggerAction(action_id.clone());
            control_stage_step(actor, text!("StageAction({action_id})"), command, env).await
        }
        ScreenTestStep::StepFrames { count } => {
            let command = SandboxStageCommand::StepFrames(*count);
            control_stage_step(actor, text!("StepFrames({count})"), command, env).await
        }
    }
}

async fn drive_step(
    sandbox_id: u64,
    action: SandboxAction,
    env: &mut Env<Sampled<(CallToolRequest,)>>,
) -> ScreenTestStepOutcome {
    let req = DriveUiSandbox { sandbox_id, action };
    match env.call_typed(&req).await {
        Ok(applied) => ScreenTestStepOutcome::InputApplied(applied),
        Err(error) => ScreenTestStepOutcome::StepError { detail: text!("{error}") },
    }
}

async fn control_stage_step(
    actor: Option<&ActorPath>,
    label: Str,
    command: SandboxStageCommand,
    env: &mut Env<Sampled<(CallToolRequest,)>>,
) -> ScreenTestStepOutcome {
    let Some(actor_path) = actor else {
        return ScreenTestStepOutcome::StageControlled {
            command: label,
            delivered: false,
            detail: Some(Str::from_static("sandbox actor path is unknown")),
        };
    };

    let req = ControlStageActorTool { actor: actor_path.clone(), command };
    match env.call_typed(&req).await {
        Ok(_) => ScreenTestStepOutcome::StageControlled { command: label, delivered: true, detail: None },
        Err(error) => {
            ScreenTestStepOutcome::StageControlled { command: label, delivered: false, detail: Some(text!("{error}")) }
        }
    }
}

async fn collect_sandbox_actor_logs(actor: Option<&ActorPath>, env: &mut Env<Sampled<(CallToolRequest,)>>) -> Vec<Str> {
    let Some(actor_path) = actor else {
        return Vec::new();
    };
    let req =
        ReadLog { actor: actor_path.clone(), since: None, level: Some(LogLevel::Warn), contains: None, most: Some(20) };
    let Ok(log) = env.call_typed(&req).await else {
        return Vec::new();
    };

    log.entries.into_iter().map(|entry| format_logged_entry(entry.entry)).collect()
}

/// Opens an isolated offscreen UI sandbox running a completed Sabi build's locked `.wasm` (used by swarm fences).
#[derive(Debug, Clone, Copy, Default)]
pub struct OpenBuildUiSandboxProgram;

impl Program for OpenBuildUiSandboxProgram {
    const NAME: ProgramName = ProgramName::new("bloomery.sandbox.open_build_ui_sandbox");
    const DOC: &'static str = OpenBuildUiSandbox::DOC;

    type Mode = Sampled<(CallToolRequest,)>;
    type Input = OpenBuildUiSandbox;
    type Result = SandboxInfo;

    async fn run(&self, input: &OpenBuildUiSandbox, env: &mut Env<Self::Mode>) -> Result<SandboxInfo, FaultError> {
        Ok(env.call_typed(input).await?)
    }
}

/// Inspects an offscreen UI sandbox's widget tree and audit findings (used by swarm fences).
#[derive(Debug, Clone, Copy, Default)]
pub struct InspectUiSandboxProgram;

impl Program for InspectUiSandboxProgram {
    const NAME: ProgramName = ProgramName::new("bloomery.sandbox.inspect_ui_sandbox");
    const DOC: &'static str = InspectUiSandbox::DOC;

    type Mode = Sampled<(CallToolRequest,)>;
    type Input = InspectUiSandbox;
    type Result = <InspectUiSandbox as ToolSpec>::Output;

    async fn run(
        &self,
        input: &InspectUiSandbox,
        env: &mut Env<Self::Mode>,
    ) -> Result<<InspectUiSandbox as ToolSpec>::Output, FaultError> {
        Ok(env.call_typed(input).await?)
    }
}

/// Captures an offscreen UI sandbox's rendered GPU texture as a PNG [`MediaResult`] (used by swarm fences).
#[derive(Debug, Clone, Copy, Default)]
pub struct CaptureUiSandboxProgram;

impl Program for CaptureUiSandboxProgram {
    const NAME: ProgramName = ProgramName::new("bloomery.sandbox.capture_ui_sandbox");
    const DOC: &'static str = CaptureUiSandbox::DOC;

    type Mode = Sampled<(CallToolRequest,)>;
    type Input = CaptureUiSandbox;
    type Result = MediaResult;

    async fn run(&self, input: &CaptureUiSandbox, env: &mut Env<Self::Mode>) -> Result<MediaResult, FaultError> {
        let image = env.call_typed(input).await?;
        let data = env.stage(&Blob(image.png))?;

        Ok(MediaResult { text: image.text, attachments: vec![MediaRef { media_type: MediaType::ImagePng, data }] })
    }
}

fn format_logged_entry(entry: aethereal_tools::LoggedEntry) -> Str {
    match entry {
        aethereal_tools::LoggedEntry::Line { level, text } => text!("[{level:?}] {text}"),
        aethereal_tools::LoggedEntry::Failed(message) => text!("failed: {message}"),
        aethereal_tools::LoggedEntry::EndFailed(message) => text!("end_failed: {message}"),
        aethereal_tools::LoggedEntry::Dropped(message) => text!("dropped: {message}"),
        aethereal_tools::LoggedEntry::Unbrought(message) => text!("unbrought: {message}"),
        aethereal_tools::LoggedEntry::JobFaulted(message) => text!("job_faulted: {message}"),
        aethereal_tools::LoggedEntry::Unread(message) => text!("unread: {message}"),
    }
}
