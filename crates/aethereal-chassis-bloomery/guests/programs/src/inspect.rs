//! Unified read-only screen observation (`inspect_screen`) and engine diagnostics (`read_diagnostics`) programs
//! (ADR-0043, ADR-0044, ADR-0053, ADR-0056, ADR-0069).
//!
//! [`InspectScreenProgram`] returns [`MediaResult`] so screenshot captures are staged as journal PNG [`Blob`]s and
//! delivered natively as multimodal image attachments alongside the structured widget-tree / layout-audit JSON report.

use crate::sandbox::OpenBuildUiSandbox;
use aethereal_bloomery_effects::tools::{CallToolEnv as _, CallToolRequest};
use aethereal_bloomery_journal::{Blob, Seq};
use aethereal_bloomery_llm::{MediaRef, MediaResult, MediaType};
use aethereal_bloomery_program::{Env, FaultError, Program, ProgramName, Sampled};
use aethereal_data::{ActorPath, Budget, KindName, Plain, SchemaNodes, Str, text, to_bytes, to_json};
use aethereal_render::{Capture, Crop, ReadRenderStats, RenderStats};
use aethereal_tools::{
    ActorLog, EngineFigures, LogLevel, ReadEngineStats, ReadLog, ReadRecent, ReadRecentStalls, RecentLog,
    RecentStallsReport, StallDetail, StallOrder,
};
use aethereal_ui::{
    CaptureUiSandbox, CloseUiSandbox, InspectBoardScreen, InspectUiSandbox, ListScreens, PinName, ScreenInspected,
};
use aethereal_window::WindowId;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write as _;

/// Maximum JSON budget when serializing structured `inspect_screen` / `test_screen` reports into `MediaResult.text`.
const REPORT_JSON_BUDGET_BYTES: usize = 1 << 20;

/// Serializes any [`Plain`] report struct into compact JSON for [`MediaResult::text`].
pub fn encode_report_json<T: Plain>(report: &T) -> Result<Str, FaultError> {
    let bytes = to_bytes(report).map_err(|error| FaultError::new(text!("failed to encode report bytes: {error}")))?;
    let schema = SchemaNodes::of(&T::SHAPE);
    let json = to_json(&schema, &bytes, &mut Budget::new(REPORT_JSON_BUDGET_BYTES))
        .map_err(|error| FaultError::new(text!("failed to serialize report JSON: {error}")))?;

    Ok(Str::from_owned(json))
}

/// Which screen surface `inspect_screen` observes read-only.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "bloomery.inspect.target")]
pub enum InspectTarget {
    /// Observe a live pinned board screen (e.g. `desk`, `pong`) and/or the live OS window.
    Live {
        /// Optional pinned screen name on the board (required for `include_tree` when multiple screens are pinned).
        screen: Option<PinName>,
        /// Optional OS window identifier for screenshot capture (defaults to primary window `0`).
        window: Option<WindowId>,
    },
    /// Observe an unpromoted Sabi build's `.wasm` in a temporary offscreen sandbox (auto-closed on return).
    Build {
        /// Completed Sabi build sequence number returned by `submit_patch`.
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
}

/// Input of `inspect_screen`: read-only observation of a live board screen/window or a compiled `.wasm` build.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "bloomery.inspect.screen_input")]
pub struct InspectScreenInput {
    /// Surface to inspect (`Live` board/window or unpromoted `Build`).
    pub target: InspectTarget,
    /// Include the laid-out widget tree (bounds, text, source spans) and deterministic layout/contrast audit findings
    /// (defaults to `true`).
    pub include_tree: Option<bool>,
    /// Capture a PNG screenshot delivered natively as a multimodal image attachment (defaults to `false`).
    pub include_screenshot: Option<bool>,
    /// Optional crop region in frame pixels when capturing a screenshot.
    pub crop: Option<Crop>,
    /// Maximum pixel length of the captured PNG's longer side.
    pub longest: Option<u32>,
    /// Optional canonical `KeyPath` string (from X-ray or prior inspection) to scope the widget tree & audit.
    pub focus_path: Option<Str>,
    /// Whether to include non-interactive nodes in the widget tree (defaults to `true`).
    pub include_non_interactive: Option<bool>,
}

/// Structured observation summary serialized as JSON in [`MediaResult::text`] by `inspect_screen`.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "bloomery.inspect.screen_report")]
pub struct InspectScreenReport {
    /// Laid-out widget tree and deterministic UX/layout audit findings when `include_tree` is enabled.
    pub tree: Option<ScreenInspected>,
    /// Frame/image dimensions text from capture when `include_screenshot` is enabled.
    pub screenshot: Option<Str>,
}

/// Read-only screen observation program (`inspect_screen`) replacing separate `inspect_screen` + `capture_frame` tools.
#[derive(Debug, Clone, Copy, Default)]
pub struct InspectScreenProgram;

impl Program for InspectScreenProgram {
    const NAME: ProgramName = ProgramName::new("bloomery.inspect.inspect_screen");
    const DOC: &'static str = "Read-only observation of a `Live` board screen/window or unpromoted Sabi `Build`:                                returns the laid-out widget tree with source spans & deterministic layout/contrast                                audit (`include_tree`, default true) and/or a native multimodal PNG screenshot                                (`include_screenshot`, default false; supports `crop`, `longest`, `focus_path`,                                `include_non_interactive`). Temporary build sandboxes auto-close on return.";

    type Mode = Sampled<(CallToolRequest,)>;
    type Input = InspectScreenInput;
    type Result = MediaResult;

    async fn run(&self, input: &InspectScreenInput, env: &mut Env<Self::Mode>) -> Result<MediaResult, FaultError> {
        let want_tree = input.include_tree.unwrap_or(true);
        let want_screenshot = input.include_screenshot.unwrap_or(false);
        if !want_tree && !want_screenshot {
            return Err(FaultError::new(Str::from_static(
                "`inspect_screen` requires `include_tree: true` or `include_screenshot: true`",
            )));
        }

        match &input.target {
            InspectTarget::Live { screen, window } => {
                inspect_live(input, screen.as_ref(), *window, want_tree, want_screenshot, env).await
            }
            InspectTarget::Build { build, kind, width, height, scale, name } => {
                let open = OpenBuildUiSandbox {
                    build: build.value(),
                    kind: kind.clone(),
                    width: *width,
                    height: *height,
                    scale: *scale,
                    name: name.clone(),
                };
                inspect_build(input, &open, want_tree, want_screenshot, env).await
            }
        }
    }
}

async fn inspect_live(
    input: &InspectScreenInput,
    screen: Option<&PinName>,
    window: Option<WindowId>,
    want_tree: bool,
    want_screenshot: bool,
    env: &mut Env<Sampled<(CallToolRequest,)>>,
) -> Result<MediaResult, FaultError> {
    let mut tree = None;
    if want_tree {
        let target_screen = resolve_live_screen_name(screen, env).await?;
        let req = InspectBoardScreen {
            name: target_screen,
            focus_path: input.focus_path.clone(),
            include_non_interactive: input.include_non_interactive,
        };
        tree = Some(env.call_typed(&req).await?);
    }

    let mut screenshot = None;
    let mut attachments = Vec::new();
    if want_screenshot {
        let capture = Capture { window: window.unwrap_or(WindowId::PRIMARY), crop: input.crop, longest: input.longest };
        let image = env.call_typed(&capture).await?;
        let data = env.stage(&Blob(image.png))?;
        screenshot = Some(image.text);
        attachments.push(MediaRef { media_type: MediaType::ImagePng, data });
    }

    let text = encode_report_json(&InspectScreenReport { tree, screenshot })?;
    Ok(MediaResult { text, attachments })
}

async fn inspect_build(
    input: &InspectScreenInput,
    open: &OpenBuildUiSandbox,
    want_tree: bool,
    want_screenshot: bool,
    env: &mut Env<Sampled<(CallToolRequest,)>>,
) -> Result<MediaResult, FaultError> {
    let info = env.call_typed(open).await?;
    let sandbox_id = info.sandbox_id;
    let outcome = inspect_open_sandbox(sandbox_id, input, want_tree, want_screenshot, env).await;
    let close_req = CloseUiSandbox { sandbox_id };
    let _ = env.call_typed(&close_req).await;

    outcome
}

async fn inspect_open_sandbox(
    sandbox_id: u64,
    input: &InspectScreenInput,
    want_tree: bool,
    want_screenshot: bool,
    env: &mut Env<Sampled<(CallToolRequest,)>>,
) -> Result<MediaResult, FaultError> {
    let mut tree = None;
    if want_tree {
        let req = InspectUiSandbox {
            sandbox_id,
            focus_path: input.focus_path.clone(),
            include_non_interactive: input.include_non_interactive,
        };
        tree = Some(env.call_typed(&req).await?);
    }

    let mut screenshot = None;
    let mut attachments = Vec::new();
    if want_screenshot {
        let capture = CaptureUiSandbox { sandbox_id, crop: input.crop, longest: input.longest };
        let image = env.call_typed(&capture).await?;
        let data = env.stage(&Blob(image.png))?;
        screenshot = Some(image.text);
        attachments.push(MediaRef { media_type: MediaType::ImagePng, data });
    }

    let text = encode_report_json(&InspectScreenReport { tree, screenshot })?;
    Ok(MediaResult { text, attachments })
}

async fn resolve_live_screen_name(
    explicit: Option<&PinName>,
    env: &mut Env<Sampled<(CallToolRequest,)>>,
) -> Result<PinName, FaultError> {
    if let Some(name) = explicit {
        return Ok(name.clone());
    }

    let listed = env.call_typed(&ListScreens).await?;
    if listed.screens.len() == 1 {
        return Ok(listed.screens[0].name.clone());
    }

    let mut available = String::new();
    for (index, item) in listed.screens.iter().enumerate() {
        if index > 0 {
            available.push_str(", ");
        }
        let _ = write!(available, "`{}`", item.name);
    }
    Err(FaultError::new(text!(
        "`inspect_screen` with `include_tree: true` requires `target.Live.screen` (live screens: {available})"
    )))
}

/// Which engine telemetry or log source `read_diagnostics` queries.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.diagnostics.query")]
pub enum DiagnosticsQuery {
    /// Read log entries for a single actor by `ActorPath` (`actor_logs`).
    ActorLogs {
        /// Exact path of the actor whose log is read.
        actor: ActorPath,
        /// Optional starting sequence number from a prior response's `next`.
        since: Option<u64>,
        /// Minimum log level (`Info` when omitted).
        level: Option<LogLevel>,
        /// Optional substring filter.
        contains: Option<Str>,
        /// Maximum entries to return (`100` when omitted).
        most: Option<u32>,
    },
    /// Read recent log entries across every actor in the engine (`read_recent`).
    RecentEvents {
        /// Optional starting step number from a prior response's `next`.
        since: Option<u64>,
        /// Minimum log level (`Info` when omitted).
        level: Option<LogLevel>,
        /// Optional substring filter.
        contains: Option<Str>,
        /// Maximum entries to return.
        most: Option<u32>,
    },
    /// Read engine memory, blob store, guest memory, and mailbox backlog statistics (`engine_stats`).
    EngineStats {
        /// Maximum largest guests / backlogs to report (`8` when omitted).
        most: Option<u32>,
    },
    /// Read renderer frame, GPU memory, atlas, and pass-timing statistics (`render_stats`).
    RenderStats {
        /// Whether to wait for and include GPU pass timings (defaults to `true`).
        gpu_times: Option<bool>,
    },
    /// Read recent stalled turns and causal mail chains (`recent_stalls`).
    RecentStalls {
        /// Which bucket to return (`Recent` when omitted, or `Slowest`).
        order: Option<StallOrder>,
        /// Detail level (`Summary` when omitted, or `Full`).
        detail: Option<StallDetail>,
        /// Maximum stalled steps to return (`3` when omitted, max `8`).
        most: Option<u32>,
        /// Minimum step or turn duration in milliseconds.
        min_millis: Option<u32>,
    },
}

/// Input of `read_diagnostics`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.diagnostics.input")]
pub struct ReadDiagnosticsInput {
    /// Diagnostic source and filter parameters to query.
    pub query: DiagnosticsQuery,
}

/// Output of `read_diagnostics`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.diagnostics.output")]
#[allow(clippy::large_enum_variant, reason = "Plain wire enum returns each diagnostics payload directly")]
pub enum DiagnosticsOutput {
    /// Result of `DiagnosticsQuery::ActorLogs`.
    ActorLogs(ActorLog),
    /// Result of `DiagnosticsQuery::RecentEvents`.
    RecentEvents(RecentLog),
    /// Result of `DiagnosticsQuery::EngineStats`.
    EngineStats(EngineFigures),
    /// Result of `DiagnosticsQuery::RenderStats`.
    RenderStats(RenderStats),
    /// Result of `DiagnosticsQuery::RecentStalls`.
    RecentStalls(RecentStallsReport),
}

/// Unified telemetry and log query program (`read_diagnostics`) replacing 5 fragmented engine-inspection tools.
#[derive(Debug, Clone, Copy, Default)]
pub struct ReadDiagnosticsProgram;

impl Program for ReadDiagnosticsProgram {
    const NAME: ProgramName = ProgramName::new("bloomery.inspect.read_diagnostics");
    const DOC: &'static str = "Read engine logs, memory, render timings, or stalls. Read only. `query` is a JSON \
                               object of one member: `ActorLogs` (`actor`, `since`, `level`, `contains`, `most`), \
                               `RecentEvents` (`since`, `level`, `contains`, `most`), `EngineStats` (`most`), \
                               `RenderStats` (`gpu_times`), or `RecentStalls` (`order`, `detail`, `most`, \
                               `min_millis`). Only `actor` is required; pass `{}` for the defaults. `level` is \
                               `Debug`, `Info`, `Warn`, or `Error`; `order` is `Recent` or `Slowest`; `detail` is \
                               `Summary` or `Full`. Examples: \
                               `{\"query\":{\"RecentEvents\":{\"level\":\"Warn\",\"most\":20}}}`; \
                               `{\"query\":{\"EngineStats\":{}}}`; \
                               `{\"query\":{\"RecentStalls\":{\"order\":\"Slowest\",\"detail\":\"Full\"}}}`.";

    type Mode = Sampled<(CallToolRequest,)>;
    type Input = ReadDiagnosticsInput;
    type Result = DiagnosticsOutput;

    async fn run(
        &self,
        input: &ReadDiagnosticsInput,
        env: &mut Env<Self::Mode>,
    ) -> Result<DiagnosticsOutput, FaultError> {
        let output = match &input.query {
            DiagnosticsQuery::ActorLogs { actor, since, level, contains, most } => {
                let req = ReadLog {
                    actor: actor.clone(),
                    since: *since,
                    level: *level,
                    contains: contains.clone(),
                    most: *most,
                };
                DiagnosticsOutput::ActorLogs(env.call_typed(&req).await?)
            }
            DiagnosticsQuery::RecentEvents { since, level, contains, most } => {
                let req = ReadRecent { since: *since, level: *level, contains: contains.clone(), most: *most };
                DiagnosticsOutput::RecentEvents(env.call_typed(&req).await?)
            }
            DiagnosticsQuery::EngineStats { most } => {
                let req = ReadEngineStats { most: *most };
                DiagnosticsOutput::EngineStats(env.call_typed(&req).await?)
            }
            DiagnosticsQuery::RenderStats { gpu_times } => {
                let req = ReadRenderStats { gpu_times: *gpu_times };
                DiagnosticsOutput::RenderStats(env.call_typed(&req).await?)
            }
            DiagnosticsQuery::RecentStalls { order, detail, most, min_millis } => {
                let req = ReadRecentStalls { order: *order, detail: *detail, most: *most, min_millis: *min_millis };
                DiagnosticsOutput::RecentStalls(env.call_typed(&req).await?)
            }
        };

        Ok(output)
    }
}
