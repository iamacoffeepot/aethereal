//! Engine inspection tools offered to the desk's agent as programs (ADR-0043, ADR-0044, ADR-0053, ADR-0064 §7,
//! ADR-0069 §4): [`ReadRecentProgram`] (`read_recent`), [`ActorLogsProgram`] (`actor_logs`), [`CaptureFrameProgram`]
//! (`capture_frame`), [`EngineStatsProgram`] (`engine_stats`), [`RenderStatsProgram`] (`render_stats`), and
//! [`RecentStallsProgram`] (`recent_stalls`).
//!
//! Each forwards directly to the engine's own registered tool through the `CallToolRequest` effect, reusing the exact
//! input/output specs of `aethereal-tools` and `aethereal-render`. [`CaptureFrameProgram`] stages the returned PNG
//! bytes as a journal [`Blob`] and returns [`MediaResult`] so both direct LLM sessions and ACP/MCP agents see the
//! image natively.

use aethereal_bloomery_effects::tools::{CallToolEnv as _, CallToolRequest};
use aethereal_bloomery_journal::Blob;
use aethereal_bloomery_llm::{MediaRef, MediaResult, MediaType};
use aethereal_bloomery_program::{Env, FaultError, Program, ProgramName, Sampled};
use aethereal_render::{Capture, ReadRenderStats, RenderStats};
use aethereal_tools::{
    ActorLog, EngineFigures, ReadEngineStats, ReadLog, ReadRecent, ReadRecentStalls, RecentLog, RecentStallsReport,
    ToolSpec,
};
use alloc::vec;

/// Reads recent log entries across every actor in the engine, by asking `LogsTool` through `read_recent`.
#[derive(Debug, Clone, Copy, Default)]
pub struct ReadRecentProgram;

impl Program for ReadRecentProgram {
    const NAME: ProgramName = ProgramName::new("bloomery.inspect.read_recent");
    const DOC: &'static str = ReadRecent::DOC;

    type Mode = Sampled<(CallToolRequest,)>;
    type Input = ReadRecent;
    type Result = RecentLog;

    async fn run(&self, input: &ReadRecent, env: &mut Env<Self::Mode>) -> Result<RecentLog, FaultError> {
        Ok(env.call_typed(input).await?)
    }
}

/// Reads log entries for a single actor by path, by asking `LogsTool` through `actor_logs`.
#[derive(Debug, Clone, Copy, Default)]
pub struct ActorLogsProgram;

impl Program for ActorLogsProgram {
    const NAME: ProgramName = ProgramName::new("bloomery.inspect.actor_logs");
    const DOC: &'static str = ReadLog::DOC;

    type Mode = Sampled<(CallToolRequest,)>;
    type Input = ReadLog;
    type Result = ActorLog;

    async fn run(&self, input: &ReadLog, env: &mut Env<Self::Mode>) -> Result<ActorLog, FaultError> {
        Ok(env.call_typed(input).await?)
    }
}

/// Captures the next frame drawn onto a window as a PNG image, staging the PNG into a [`MediaResult`] so the model
/// receives the rendered pixels alongside the capture dimensions.
#[derive(Debug, Clone, Copy, Default)]
pub struct CaptureFrameProgram;

impl Program for CaptureFrameProgram {
    const NAME: ProgramName = ProgramName::new("bloomery.inspect.capture_frame");
    const DOC: &'static str = Capture::DOC;

    type Mode = Sampled<(CallToolRequest,)>;
    type Input = Capture;
    type Result = MediaResult;

    async fn run(&self, input: &Capture, env: &mut Env<Self::Mode>) -> Result<MediaResult, FaultError> {
        let image = env.call_typed(input).await?;
        let data = env.stage(&Blob(image.png))?;

        Ok(MediaResult { text: image.text, attachments: vec![MediaRef { media_type: MediaType::ImagePng, data }] })
    }
}

/// Reads the engine's memory, blob store, guest memory, and mailbox backlog figures through `engine_stats`.
#[derive(Debug, Clone, Copy, Default)]
pub struct EngineStatsProgram;

impl Program for EngineStatsProgram {
    const NAME: ProgramName = ProgramName::new("bloomery.inspect.engine_stats");
    const DOC: &'static str = ReadEngineStats::DOC;

    type Mode = Sampled<(CallToolRequest,)>;
    type Input = ReadEngineStats;
    type Result = EngineFigures;

    async fn run(&self, input: &ReadEngineStats, env: &mut Env<Self::Mode>) -> Result<EngineFigures, FaultError> {
        Ok(env.call_typed(input).await?)
    }
}

/// Reads the renderer's frame, GPU memory, atlas, and pass-timing statistics through `render_stats`.
#[derive(Debug, Clone, Copy, Default)]
pub struct RenderStatsProgram;

impl Program for RenderStatsProgram {
    const NAME: ProgramName = ProgramName::new("bloomery.inspect.render_stats");
    const DOC: &'static str = ReadRenderStats::DOC;

    type Mode = Sampled<(CallToolRequest,)>;
    type Input = ReadRenderStats;
    type Result = RenderStats;

    async fn run(&self, input: &ReadRenderStats, env: &mut Env<Self::Mode>) -> Result<RenderStats, FaultError> {
        Ok(env.call_typed(input).await?)
    }
}

/// Reads recent stalled steps and their causal mail chains through `recent_stalls`.
#[derive(Debug, Clone, Copy, Default)]
pub struct RecentStallsProgram;

impl Program for RecentStallsProgram {
    const NAME: ProgramName = ProgramName::new("bloomery.inspect.recent_stalls");
    const DOC: &'static str = ReadRecentStalls::DOC;

    type Mode = Sampled<(CallToolRequest,)>;
    type Input = ReadRecentStalls;
    type Result = RecentStallsReport;

    async fn run(&self, input: &ReadRecentStalls, env: &mut Env<Self::Mode>) -> Result<RecentStallsReport, FaultError> {
        Ok(env.call_typed(input).await?)
    }
}
