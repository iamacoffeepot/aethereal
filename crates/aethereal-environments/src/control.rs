//! The [`TestControl`] child-engine root actor declaration (ADR-0006, ADR-0077).
//!
//! Every build sees [`TestControl`] (erased in non-`host` builds via `erase(without = "host")`) so WASM guest crates
//! can declare `#[actor(parent = TestControl)]` and speak [`ReportPass`], [`ReportFail`], [`RecordEvidence`],
//! [`ReadFrame`], and [`AdvanceFrames`] to `turn.parent()` without linking any host runtime code.

use crate::{
    AdvanceFrames, FrameCapture, FramesAdvanced, ReadFrame, RecordEvidence, ReportFail, ReportPass, ScenarioConfig,
};
use aethereal_actor::{Bytes, Given, Handle, Held, Reply, actor};
use aethereal_data::{Bound, KindName, Str};
use alloc::collections::BTreeMap;
use alloc::vec::Vec;
#[cfg(feature = "host")]
use {
    crate::Scenario,
    crate::host::{FramesStepped, ReadBackCtx, VerdictSink},
    aethereal_actor::{Answered, Beginning, Ended, Fault, Source, Turn},
    aethereal_render::readback::Pixels,
};

/// Pending [`ReadFrame`] call awaiting GPU pixel readback from `Renderer`.
#[derive(Bound)]
#[kind(name = "aether.env.pending_frame_read")]
pub(crate) struct PendingFrameRead {
    pub(crate) held: Held<FrameCapture>,
    pub(crate) label: Str,
}

/// Startup configuration for [`TestControl`] inside a child `Engine`.
#[aethereal_data::kind(name = "aether.env.test_control_config", erase(without = "host"))]
#[derive(Bound)]
pub struct TestControlConfig {
    /// Shared verdict and render-control sink observed by the host stepping loop after each step.
    pub sink: Given<VerdictSink>,
    /// Host source delivering [`FramesStepped`] completions after `AdvanceFrames` cycles settle.
    pub frame_events: Given<Source<FramesStepped>>,
    /// Scenario actor kind to spawn beneath `TestControl`.
    pub scenario_kind: KindName,
    /// Encoded config handed to the scenario actor's `begin`.
    pub scenario_config: ScenarioConfig,
    /// Loaded guest module blobs in the child engine when spawning directly without `Library`.
    pub modules: Vec<Bytes>,
    /// Whether `modules` were already published as `Library` heads.
    pub spawn_from_library: bool,
}

/// Built-in root installed inside every sandboxed child `Engine` (ADR-0077).
///
/// Spawns the guest scenario actor (`#[actor(parent = TestControl)]`), watches it for unexpected faults or traps,
/// records [`ReportPass`], [`ReportFail`], and [`RecordEvidence`] verdicts, and serves [`AdvanceFrames`] and
/// [`ReadFrame`] when offscreen GPU rendering is enabled.
#[aethereal_data::kind(name = "aether.env.test_control", erase(without = "host"))]
#[derive(Bound)]
pub struct TestControl {
    pub(crate) sink: Handle<VerdictSink>,
    pub(crate) frame_events: Handle<Source<FramesStepped>>,
    pub(crate) next_seq: u64,
    pub(crate) pending_reads: BTreeMap<u64, PendingFrameRead>,
    pub(crate) pending_advances: BTreeMap<u64, Held<FramesAdvanced>>,
}

#[actor(spawns(Scenario), run(with = "host"))]
impl TestControl {
    fn begin(config: TestControlConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        Self::handle_begin(config, turn)
    }

    #[tell]
    fn report_pass(&mut self, report: ReportPass, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_report_pass(report, turn)
    }

    #[tell]
    fn report_fail(&mut self, report: ReportFail, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_report_fail(report, turn)
    }

    #[tell]
    fn record_evidence(&mut self, item: RecordEvidence, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_record_evidence(item, turn)
    }

    #[request]
    fn read_frame(&mut self, request: ReadFrame, turn: &mut Turn<'_, Self>) -> Result<Reply<FrameCapture>, Fault> {
        self.handle_read_frame(request, turn)
    }

    #[request]
    fn advance_frames(
        &mut self,
        request: AdvanceFrames,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<FramesAdvanced>, Fault> {
        self.handle_advance_frames(request, turn)
    }

    #[cfg(feature = "host")]
    #[tell]
    fn frames_stepped(&mut self, stepped: FramesStepped, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_frames_stepped(stepped, turn)
    }

    #[answer]
    fn on_pixels(
        &mut self,
        (answered, ctx): (Answered<Pixels>, ReadBackCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.handle_pixels(answered, ctx, turn)
    }

    #[ended]
    fn scenario_ended(&mut self, ended: Ended, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_scenario_ended(ended, turn)
    }
}
