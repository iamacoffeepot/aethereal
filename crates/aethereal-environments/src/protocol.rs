//! Typed protocols spoken between scenario guests, [`TestControl`](crate::TestControl), callers, and the host
//! [`Environments`](crate::Environments) root (ADR-0042, ADR-0077).

use crate::{EnvironmentId, EnvironmentOutcome, EnvironmentSpec};
use aethereal_actor::{Bytes, protocol};
use aethereal_data::{Bound, Plain, Str};
use alloc::vec::Vec;

/// Sent by [`TestControl`](crate::TestControl) to the spawned guest scenario actor immediately after spawn so the
/// scenario begins with a full [`Turn`](aethereal_actor::Turn).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.env.start_scenario")]
pub struct StartScenario;

/// Minimal 1-message entrypoint protocol implemented by every guest scenario actor (`#[actor(parent = TestControl)]`).
#[protocol(StartScenario)]
pub struct Scenario;

/// Sent by a scenario actor to [`TestControl`](crate::TestControl) to conclude the environment run with a pass verdict.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.env.report_pass")]
pub struct ReportPass {
    /// Short summary describing what the scenario verified.
    pub summary: Str,
}

/// Sent by a scenario actor to [`TestControl`](crate::TestControl) to conclude the environment run with a failure.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.env.report_fail")]
pub struct ReportFail {
    /// Diagnostic explanation of why the scenario failed.
    pub reason: Str,
}

/// Sent by a scenario actor to [`TestControl`](crate::TestControl) to attach labeled binary evidence to the run outcome.
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "aether.env.record_evidence")]
pub struct RecordEvidence {
    /// Label naming the evidence payload.
    pub label: Str,
    /// Opaque evidence payload held in an engine blob (ADR-0042).
    pub bytes: Bytes,
}

/// Protocol spoken to [`TestControl`](crate::TestControl) inside every child environment (ADR-0077).
#[protocol(ReportPass, ReportFail, RecordEvidence)]
pub struct TestControlProtocol;

/// Request sent to [`Environments`](crate::Environments) asking it to execute one sandboxed child environment.
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "aether.env.run_environment")]
pub struct RunEnvironment {
    /// Declarative specification of the child environment.
    pub spec: EnvironmentSpec,
}

/// Reply to [`RunEnvironment`] carrying the assigned [`EnvironmentId`] and terminal [`EnvironmentOutcome`].
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "aether.env.environment_result")]
pub struct EnvironmentResult {
    /// Monotonic identifier assigned to this run by [`Environments`](crate::Environments).
    pub id: EnvironmentId,
    /// Terminal outcome of the sandboxed run.
    pub outcome: EnvironmentOutcome,
}

/// Request sent to [`Environments`](crate::Environments) querying which capabilities this host vendors.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "aether.env.list_capabilities")]
pub struct ListCapabilities;

/// Reply to [`ListCapabilities`] listing sorted canonical names of all host-vendored capabilities.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.env.capability_list")]
pub struct CapabilityList {
    /// Sorted list of vendored capability names (built-in plus custom host capabilities and host mounts).
    pub capabilities: Vec<Str>,
}

/// Protocol spoken to the host [`Environments`](crate::Environments) root (ADR-0077).
#[protocol(
    RunEnvironment(answers = EnvironmentResult),
    ListCapabilities(answers = CapabilityList)
)]
pub struct EnvironmentsProtocol;
