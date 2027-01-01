//! Host-side implementation of [`TestControl`] and the internal `Library` module publisher root (ADR-0077).

use super::RawEvidenceItem;
use crate::{
    RecordEvidence, ReportFail, ReportPass, Scenario, ScenarioConfig, StartScenario, TestControl, TestControlConfig,
};
use aethereal_actor::{
    Answered, Beginning, Bytes, Ended, Fault, Given, Handle, How, Origin, Refused, Resource, Spawn, Turn, actor, path,
};
use aethereal_data::{Bound, Plain, Str, text};
use aethereal_library::{BytesPublished, Library, PublishBytes};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::vec::Vec;

/// Terminal verdict state observed by the host stepping loop after each step.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum VerdictState {
    /// Scenario is still running and has not reported pass or fail yet.
    #[default]
    Pending,
    /// Scenario reported [`ReportPass`].
    Passed { summary: Str },
    /// Scenario reported [`ReportFail`], trapped, or failed to spawn.
    Failed { reason: Str },
}

/// Verdict plus accumulated evidence recorded by [`TestControl`].
#[derive(Debug, Default)]
pub struct VerdictRecord {
    pub state: VerdictState,
    pub evidence: Vec<RawEvidenceItem>,
}

/// Shared verdict channel handed into [`TestControl`] and inspected between child `Engine` steps.
///
/// Its lock is its own, as the runner reads the verdict outside the child `Engine` between steps.
#[derive(Clone, Default)]
pub struct VerdictSink {
    record: Arc<Mutex<VerdictRecord>>,
}

impl Resource for VerdictSink {}

impl VerdictSink {
    /// Creates a fresh pending verdict sink.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Records a pass verdict if no terminal verdict has been recorded yet.
    pub fn pass(&self, summary: Str) {
        let mut record = self.locked();
        if matches!(record.state, VerdictState::Pending) {
            record.state = VerdictState::Passed { summary };
        }
    }

    /// Records a fail verdict if no terminal verdict has been recorded yet.
    pub fn fail(&self, reason: Str) {
        let mut record = self.locked();
        if matches!(record.state, VerdictState::Pending) {
            record.state = VerdictState::Failed { reason };
        }
    }

    /// Appends one labeled evidence payload.
    pub fn push_evidence(&self, label: Str, bytes: Vec<u8>) {
        self.locked().evidence.push(RawEvidenceItem { label, bytes });
    }

    /// Returns whether a terminal verdict (`Passed` or `Failed`) has been recorded.
    #[must_use]
    pub fn is_decided(&self) -> bool {
        !matches!(self.locked().state, VerdictState::Pending)
    }

    /// Clones the current verdict state and evidence snapshot.
    #[must_use]
    pub fn snapshot(&self) -> (VerdictState, Vec<RawEvidenceItem>) {
        let record = self.locked();

        (record.state.clone(), record.evidence.clone())
    }

    /// Locks the verdict record, recovering cleanly if a prior holder panicked.
    fn locked(&self) -> MutexGuard<'_, VerdictRecord> {
        self.record.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl TestControl {
    /// Spawns the target scenario actor beneath `TestControl`, watches it, and sends [`StartScenario`].
    pub(crate) fn handle_begin(config: TestControlConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let mut sink = turn.take(config.sink)?;
        let config_bytes: Vec<u8> = match &config.scenario_config {
            ScenarioConfig::Empty => Vec::new(),
            ScenarioConfig::Bytes(blob) => turn.read(blob).to_vec(),
        };
        let spawned = if config.spawn_from_library {
            turn.spawn_named_raw::<Scenario>(&config.scenario_kind, None, &config_bytes)
        } else {
            spawn_from_loaded_modules(&config.modules, &config.scenario_kind, &config_bytes, turn)
        };

        match spawned {
            Ok(scenario) => {
                turn.watch(scenario);
                turn.to(scenario).send(&StartScenario)?;
            }
            Err(refused) => {
                let reason = text!("failed to spawn scenario `{}`: {refused:?}", config.scenario_kind);
                turn.open(&mut sink)?.fail(reason);
            }
        }

        Ok(Self { sink })
    }

    /// Records [`ReportPass`].
    pub(crate) fn handle_report_pass(&mut self, report: ReportPass, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.open(&mut self.sink)?.pass(report.summary);

        Ok(())
    }

    /// Records [`ReportFail`].
    pub(crate) fn handle_report_fail(&mut self, report: ReportFail, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.open(&mut self.sink)?.fail(report.reason);

        Ok(())
    }

    /// Records [`RecordEvidence`].
    pub(crate) fn handle_record_evidence(
        &mut self,
        item: RecordEvidence,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let bytes = turn.read(&item.bytes).to_vec();
        turn.open(&mut self.sink)?.push_evidence(item.label, bytes);

        Ok(())
    }

    /// Records failure if the watched scenario actor crashed or was terminated before reporting a verdict.
    pub(crate) fn handle_scenario_ended(&mut self, ended: Ended, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match ended.how() {
            How::Closed => {}
            How::Failed(why) => {
                let reason = text!("scenario actor failed before reporting a verdict: {why:?}");
                turn.open(&mut self.sink)?.fail(reason);
            }
            How::Earlier => {
                turn.open(&mut self.sink)?.fail(text!("scenario actor ended before reporting a verdict"));
            }
        }

        Ok(())
    }
}

/// Attempts to spawn `scenario_kind` from each loaded guest module blob in order until one exports the kind.
fn spawn_from_loaded_modules(
    modules: &[Bytes],
    scenario_kind: &aethereal_data::KindName,
    scenario_config: &[u8],
    turn: &mut Beginning<'_, TestControl>,
) -> Result<aethereal_actor::ProtocolRef<Scenario>, Refused> {
    let mut last_error = Refused::NotMade;
    for module in modules {
        match turn.spawn_named_raw_from::<Scenario>(Origin::Blob(module), scenario_kind, None, scenario_config) {
            Ok(actor) => return Ok(actor),
            Err(Refused::NotMade | Refused::Missing(_)) => {
                last_error = Refused::NotMade;
            }
            Err(other) => return Err(other),
        }
    }

    Err(last_error)
}

/// State of publishing `spec.modules` into the child `Engine`'s `Library` before spawning the scenario.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum PublishOutcome {
    /// Waiting for `Library::PublishBytes` to answer.
    #[default]
    Pending,
    /// All modules published cleanly into `Library`.
    Published,
    /// Publishing failed with a diagnostic reason.
    Failed(Str),
}

/// Shared publish-completion channel observed by the child runner while bootstrapping `Library`.
///
/// Its lock is its own, as the runner checks completion between steps outside the child `Engine`.
#[derive(Clone, Default)]
pub struct PublishSink {
    outcome: Arc<Mutex<PublishOutcome>>,
}

impl Resource for PublishSink {}

impl PublishSink {
    /// Creates a pending publish sink.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Records the publish outcome.
    pub fn set(&self, outcome: PublishOutcome) {
        *self.outcome.lock().unwrap_or_else(PoisonError::into_inner) = outcome;
    }

    /// Snapshots the current publish outcome.
    #[must_use]
    pub fn snapshot(&self) -> PublishOutcome {
        self.outcome.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }
}

/// Ask context for [`ModulePublisher`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.env.publish_ctx")]
pub struct PublishCtx;

/// Config for [`ModulePublisher`].
#[derive(Bound)]
#[kind(name = "aether.env.module_publisher_config")]
pub struct ModulePublisherConfig {
    pub modules: Vec<Bytes>,
    pub sink: Given<PublishSink>,
}

/// Internal child-engine root that publishes `spec.modules` into `Library` before `TestControl` spawns the scenario.
#[derive(Bound)]
#[kind(name = "aether.env.module_publisher")]
pub struct ModulePublisher {
    sink: Handle<PublishSink>,
}

#[actor(depends(Library))]
impl ModulePublisher {
    fn begin(config: ModulePublisherConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let mut sink = turn.take(config.sink)?;
        if config.modules.is_empty() {
            turn.open(&mut sink)?.set(PublishOutcome::Published);
        } else {
            turn.to(path::<Library>(())).ask(&PublishBytes { modules: config.modules }, &PublishCtx)?;
        }

        Ok(Self { sink })
    }

    #[answer]
    fn published(
        &mut self,
        (answered, PublishCtx): (Answered<BytesPublished>, PublishCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let outcome = match answered {
            Answered::Yes(BytesPublished::Published { .. }) => PublishOutcome::Published,
            Answered::Yes(other) => PublishOutcome::Failed(text!("Library refused module publish: {other:?}")),
            Answered::No(why) => PublishOutcome::Failed(text!("Library did not answer PublishBytes: {why:?}")),
        };
        turn.open(&mut self.sink)?.set(outcome);

        Ok(())
    }
}
