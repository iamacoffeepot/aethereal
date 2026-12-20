//! Offscreen `UiSandbox` tools offered to Bloomery's desk agent as programs: [`OpenUiSandboxProgram`],
//! [`OpenBuildUiSandboxProgram`], [`InspectUiSandboxProgram`], [`DriveUiSandboxProgram`],
//! [`CaptureUiSandboxProgram`], [`CloseUiSandboxProgram`], and [`ListUiSandboxesProgram`].

use aethereal_bloomery_effects::tools::{CallToolEnv as _, CallToolRequest};
use aethereal_bloomery_journal::Blob;
use aethereal_bloomery_llm::{MediaRef, MediaResult, MediaType};
use aethereal_bloomery_program::{Env, FaultError, Program, ProgramName, Sampled};
use aethereal_data::{KindName, Plain};
use aethereal_tools::{Done, ToolSpec};
use aethereal_ui::{
    CaptureUiSandbox, CloseUiSandbox, DriveUiSandbox, InspectUiSandbox, ListUiSandboxes, OpenUiSandbox, PinName,
    SandboxInfo, UiSandboxList,
};
use alloc::vec;

/// Opens an isolated offscreen UI sandbox running the unpromoted `.wasm` module produced by a completed Sabi build,
/// locked to that exact module blob without moving any live `Library` head.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "bloomery.open_build_ui_sandbox")]
pub struct OpenBuildUiSandbox {
    /// Sabi build sequence number returned by `request_build` / `build_status`.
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

impl ToolSpec for OpenBuildUiSandbox {
    const NAME: &'static str = "open_build_ui_sandbox";
    const DOC: &'static str = "Opens an isolated offscreen UI sandbox from an unpromoted Sabi build's compiled .wasm \
                               module without moving live Library heads or touching the live window. Pass a build \
                               sequence number from request_build/build_status and the screen kind to spawn; use \
                               inspect_ui_sandbox, sandbox_input, capture_ui_sandbox, and close_ui_sandbox with the \
                               returned sandbox_id.";
    type Input = Self;
    type Output = SandboxInfo;
}

/// Opens an isolated offscreen UI sandbox running a published screen kind via `open_ui_sandbox`.
#[derive(Debug, Clone, Copy, Default)]
pub struct OpenUiSandboxProgram;

impl Program for OpenUiSandboxProgram {
    const NAME: ProgramName = ProgramName::new("bloomery.sandbox.open_ui_sandbox");
    const DOC: &'static str = OpenUiSandbox::DOC;

    type Mode = Sampled<(CallToolRequest,)>;
    type Input = OpenUiSandbox;
    type Result = SandboxInfo;

    async fn run(&self, input: &OpenUiSandbox, env: &mut Env<Self::Mode>) -> Result<SandboxInfo, FaultError> {
        Ok(env.call_typed(input).await?)
    }
}

/// Opens an isolated offscreen UI sandbox running a completed Sabi build's locked `.wasm` via `open_build_ui_sandbox`.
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

/// Inspects the laid-out widget tree and deterministic UX/layout audit findings of an offscreen UI sandbox.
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

/// Dispatches synthetic pointer, scroll wheel, or keyboard actions into an offscreen UI sandbox via `sandbox_input`.
#[derive(Debug, Clone, Copy, Default)]
pub struct DriveUiSandboxProgram;

impl Program for DriveUiSandboxProgram {
    const NAME: ProgramName = ProgramName::new("bloomery.sandbox.sandbox_input");
    const DOC: &'static str = DriveUiSandbox::DOC;

    type Mode = Sampled<(CallToolRequest,)>;
    type Input = DriveUiSandbox;
    type Result = <DriveUiSandbox as ToolSpec>::Output;

    async fn run(
        &self,
        input: &DriveUiSandbox,
        env: &mut Env<Self::Mode>,
    ) -> Result<<DriveUiSandbox as ToolSpec>::Output, FaultError> {
        Ok(env.call_typed(input).await?)
    }
}

/// Captures an offscreen UI sandbox's rendered GPU texture as a PNG image, staged into a [`MediaResult`].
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

/// Closes an offscreen UI sandbox and releases its offscreen GPU texture via `close_ui_sandbox`.
#[derive(Debug, Clone, Copy, Default)]
pub struct CloseUiSandboxProgram;

impl Program for CloseUiSandboxProgram {
    const NAME: ProgramName = ProgramName::new("bloomery.sandbox.close_ui_sandbox");
    const DOC: &'static str = CloseUiSandbox::DOC;

    type Mode = Sampled<(CallToolRequest,)>;
    type Input = CloseUiSandbox;
    type Result = Done;

    async fn run(&self, input: &CloseUiSandbox, env: &mut Env<Self::Mode>) -> Result<Done, FaultError> {
        Ok(env.call_typed(input).await?)
    }
}

/// Lists all currently open offscreen UI sandboxes and the active cap via `list_ui_sandboxes`.
#[derive(Debug, Clone, Copy, Default)]
pub struct ListUiSandboxesProgram;

impl Program for ListUiSandboxesProgram {
    const NAME: ProgramName = ProgramName::new("bloomery.sandbox.list_ui_sandboxes");
    const DOC: &'static str = ListUiSandboxes::DOC;

    type Mode = Sampled<(CallToolRequest,)>;
    type Input = ListUiSandboxes;
    type Result = UiSandboxList;

    async fn run(&self, input: &ListUiSandboxes, env: &mut Env<Self::Mode>) -> Result<UiSandboxList, FaultError> {
        Ok(env.call_typed(input).await?)
    }
}
