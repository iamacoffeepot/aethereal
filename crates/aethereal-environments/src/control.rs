//! The [`TestControl`] child-engine root actor declaration (ADR-0006, ADR-0077).
//!
//! Every build sees [`TestControl`] (erased in non-`host` builds via `erase(without = "host")`) so WASM guest crates
//! can declare `#[actor(parent = TestControl)]` and send [`ReportPass`], [`ReportFail`], and [`RecordEvidence`] to
//! `path::<TestControl>(())` without linking any host runtime code.

use crate::{RecordEvidence, ReportFail, ReportPass, ScenarioConfig};
use aethereal_actor::{Bytes, Given, Handle, actor};
use aethereal_data::{Bound, KindName};
use alloc::vec::Vec;
#[cfg(feature = "host")]
use {
    crate::Scenario,
    crate::host::VerdictSink,
    aethereal_actor::{Beginning, Ended, Fault, Turn},
};

/// Startup configuration for [`TestControl`] inside a child `Engine`.
#[aethereal_data::kind(name = "aether.env.test_control_config", erase(without = "host"))]
#[derive(Bound)]
pub struct TestControlConfig {
    /// Shared verdict sink observed by the host stepping loop after each step.
    pub sink: Given<VerdictSink>,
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
/// Spawns the guest scenario actor (`#[actor(parent = TestControl)]`), watches it for unexpected faults or traps, and
/// records [`ReportPass`], [`ReportFail`], and [`RecordEvidence`] verdicts for the host runner.
#[aethereal_data::kind(name = "aether.env.test_control", erase(without = "host"))]
#[derive(Bound)]
pub struct TestControl {
    pub(crate) sink: Handle<VerdictSink>,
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

    #[ended]
    fn scenario_ended(&mut self, ended: Ended, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_scenario_ended(ended, turn)
    }
}
