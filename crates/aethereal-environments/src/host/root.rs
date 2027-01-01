//! Host implementation of the [`Environments`] root actor and its ADR-0072 blocking [`EnvRunner`] child worker
//! (ADR-0042, ADR-0072, ADR-0077).

use super::EnvironmentHost;
use super::raw::{
    RawCapabilitySpec, RawEnvironmentOutcome, RawEnvironmentSpec, RawEvidenceItem, RawFilesCapability, RawModuleSource,
    RawOverlayDiff, RawSeededFile,
};
use super::scheduler::{enqueue_fair, pop_next_fair};
use crate::{
    CapabilityList, CapabilitySpec, DEFAULT_MAX_CONCURRENT_CPU, EnvironmentId, EnvironmentOutcome, EnvironmentResult,
    EnvironmentSpec, Environments, EnvironmentsConfig, EvidenceItem, FilesCapability, ModuleSource, OverlayDiff,
    RunEnvironment, ScenarioConfig, SeededFile,
};
use aethereal_actor::{Answered, Beginning, BlockingTurn, Fault, Given, Reply, Spawn, Turn, actor};
use aethereal_data::{Bound, Plain, text};
use std::collections::{BTreeMap, VecDeque};
use std::vec::Vec;

/// Correlation context stored when [`Environments`] asks an [`EnvRunner`] blocking worker to execute one run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.env.run_job_context")]
pub struct RunJobContext {
    pub id: u64,
}

/// Startup configuration for [`EnvRunner`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.env.runner_config")]
pub struct EnvRunnerConfig;

/// Request sent to [`EnvRunner`] to execute one sandboxed child environment on its blocking turn.
#[derive(Bound)]
#[kind(name = "aether.env.execute_environment")]
pub struct ExecuteEnvironment {
    pub id: u64,
    pub spec: Given<RawEnvironmentSpec>,
    pub host: Given<EnvironmentHost>,
}

/// Reply returned by [`EnvRunner`] once the child `Engine` finishes.
#[derive(Bound)]
#[kind(name = "aether.env.run_completed")]
pub struct RunCompleted {
    pub id: u64,
    pub outcome: Given<RawEnvironmentOutcome>,
}

/// ADR-0072 blocking child actor spawned by [`Environments`] to run one child `Engine` off the parent step thread.
#[derive(Debug, Plain)]
#[kind(name = "aether.env.runner")]
pub struct EnvRunner;

#[actor(blocking, key = u64, parent = Environments)]
impl EnvRunner {
    fn begin(_: EnvRunnerConfig) -> Result<Self, Fault> {
        Ok(Self)
    }

    #[request]
    fn execute(
        &mut self,
        request: ExecuteEnvironment,
        turn: &mut BlockingTurn<'_, Self>,
    ) -> Result<RunCompleted, Fault> {
        let mut host_handle = turn.take(request.host)?;
        let mut spec_handle = turn.take(request.spec)?;
        let host = turn.open(&mut host_handle)?.clone();
        let spec = turn.open(&mut spec_handle)?.clone();
        let outcome = host.run_sync_with_cancel(&spec, &|| turn.is_cancelled());
        let outcome_handle = turn.keep(outcome)?;
        let given_outcome = turn.give(outcome_handle)?;
        turn.close();

        Ok(RunCompleted { id: request.id, outcome: given_outcome })
    }
}

impl Environments {
    /// Initializes [`Environments`] with its host registry and bounded CPU concurrency permit limit.
    pub(crate) fn handle_begin(config: EnvironmentsConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let host = turn.take(config.host)?;
        let max_concurrent_cpu = if config.max_concurrent_cpu == 0 {
            DEFAULT_MAX_CONCURRENT_CPU
        } else {
            config.max_concurrent_cpu
        };

        Ok(Self {
            host,
            max_concurrent_cpu,
            next_id: 1,
            in_flight: 0,
            held: BTreeMap::new(),
            pending_specs: BTreeMap::new(),
            caller_order: VecDeque::new(),
            caller_queues: BTreeMap::new(),
        })
    }

    /// Validates capabilities upfront, then enqueues the run on the caller's fair-scheduling queue and dispatches.
    pub(crate) fn handle_run_environment(
        &mut self,
        RunEnvironment { spec }: RunEnvironment,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<EnvironmentResult>, Fault> {
        let id = self.allocate_id();
        let raw_check = materialize_spec(&spec, turn);
        if let Some(rejected) = turn.open(&mut self.host)?.check_capabilities(&raw_check) {
            let outcome = box_outcome(rejected, turn)?;
            return Ok(Reply::Now(EnvironmentResult { id: EnvironmentId(id), outcome }));
        }

        let caller = turn.from().id().bits();
        let (held, later) = turn.hold();
        self.held.insert(id, held);
        self.pending_specs.insert(id, spec);
        enqueue_fair(&mut self.caller_order, &mut self.caller_queues, caller, id);
        self.dispatch_waiting(turn)?;

        Ok(Reply::Later(later))
    }

    /// Answers [`ListCapabilities`](crate::ListCapabilities) with all sorted host-vendored capability names.
    pub(crate) fn handle_list_capabilities(&mut self, turn: &mut Turn<'_, Self>) -> Result<CapabilityList, Fault> {
        let capabilities = turn.open(&mut self.host)?.list_capabilities();

        Ok(CapabilityList { capabilities })
    }

    /// Delivers a completed child environment result to its caller, releases the permit, and dispatches the next run.
    pub(crate) fn handle_run_completed(
        &mut self,
        answered: Answered<RunCompleted>,
        context: RunJobContext,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.in_flight = self.in_flight.saturating_sub(1);
        let outcome = match answered {
            Answered::Yes(RunCompleted { outcome, .. }) => {
                let mut handle = turn.take(outcome)?;
                let raw = turn.open(&mut handle)?.clone();
                box_outcome(raw, turn)?
            }
            Answered::No(why) => EnvironmentOutcome::Failed {
                reason: text!("environment worker failed before returning outcome: {why:?}"),
                steps_run: 0,
                elapsed_millis: 0,
                evidence: Vec::new(),
            },
        };
        if let Some(held) = self.held.remove(&context.id) {
            turn.answer(held, &EnvironmentResult { id: EnvironmentId(context.id), outcome })?;
        }

        self.dispatch_waiting(turn)?;

        Ok(())
    }

    /// Launches queued runs in round-robin caller order while CPU permits remain available.
    fn dispatch_waiting(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        while self.in_flight < self.max_concurrent_cpu {
            let Some((_, run_id)) = pop_next_fair(&mut self.caller_order, &mut self.caller_queues) else {
                break;
            };
            let Some(spec) = self.pending_specs.remove(&run_id) else {
                continue;
            };

            let raw_spec = materialize_spec(&spec, turn);
            let spec_handle = turn.keep(raw_spec)?;
            let given_spec = turn.give(spec_handle)?;
            let host_clone = turn.open(&mut self.host)?.clone();
            let host_handle = turn.keep(host_clone)?;
            let given_host = turn.give(host_handle)?;
            match turn.spawn::<EnvRunner>(&run_id, EnvRunnerConfig) {
                Ok(worker) => {
                    self.in_flight = self.in_flight.saturating_add(1);
                    turn.to(worker).ask(
                        &ExecuteEnvironment { id: run_id, spec: given_spec, host: given_host },
                        &RunJobContext { id: run_id },
                    )?;
                }
                Err(refused) => {
                    if let Some(held) = self.held.remove(&run_id) {
                        let outcome = EnvironmentOutcome::Failed {
                            reason: text!("could not spawn environment worker: {refused:?}"),
                            steps_run: 0,
                            elapsed_millis: 0,
                            evidence: Vec::new(),
                        };
                        turn.answer(held, &EnvironmentResult { id: EnvironmentId(run_id), outcome })?;
                    }
                }
            }
        }

        Ok(())
    }

    /// Allocates the next monotonic environment run id.
    fn allocate_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);

        id
    }
}

/// Materializes an actor-mail [`EnvironmentSpec`] (holding parent `Bytes` blobs) into an owned [`RawEnvironmentSpec`].
fn materialize_spec(spec: &EnvironmentSpec, turn: &Turn<'_, Environments>) -> RawEnvironmentSpec {
    let scenario_config = match &spec.scenario_config {
        ScenarioConfig::Empty => Vec::new(),
        ScenarioConfig::Bytes(blob) => turn.read(blob).to_vec(),
    };
    let modules = spec
        .modules
        .iter()
        .map(|source| match source {
            ModuleSource::Inline(blob) => RawModuleSource::Inline(turn.read(blob).to_vec()),
            ModuleSource::Digest(digest) => RawModuleSource::Digest(*digest),
        })
        .collect();
    let capabilities = spec
        .capabilities
        .iter()
        .map(|cap| match cap {
            CapabilitySpec::Library => RawCapabilitySpec::Library,
            CapabilitySpec::Daemons => RawCapabilitySpec::Daemons,
            CapabilitySpec::AudioSilent => RawCapabilitySpec::AudioSilent,
            CapabilitySpec::Files(FilesCapability::EmptyMemory) => {
                RawCapabilitySpec::Files(RawFilesCapability::EmptyMemory)
            }
            CapabilitySpec::Files(FilesCapability::SeededFiles { files, access }) => {
                let raw_files = files
                    .iter()
                    .map(|file| RawSeededFile { path: file.path.clone(), bytes: turn.read(&file.bytes).to_vec() })
                    .collect();
                RawCapabilitySpec::Files(RawFilesCapability::SeededFiles { files: raw_files, access: *access })
            }
            CapabilitySpec::Files(FilesCapability::HostMount { kind, params, access }) => {
                RawCapabilitySpec::Files(RawFilesCapability::HostMount {
                    kind: kind.clone(),
                    params: turn.read(params).to_vec(),
                    access: *access,
                })
            }
            CapabilitySpec::Custom { kind, config } => {
                RawCapabilitySpec::Custom { kind: kind.clone(), config: turn.read(config).to_vec() }
            }
        })
        .collect();

    RawEnvironmentSpec {
        scenario_kind: spec.scenario_kind.clone(),
        scenario_config,
        modules,
        capabilities,
        clock: spec.clock,
        missing_capability: spec.missing_capability,
        persistence: spec.persistence,
        timeout_millis: spec.timeout_millis,
    }
}

/// Converts a [`RawEnvironmentOutcome`] into an actor-mail [`EnvironmentOutcome`] by putting binary payloads as blobs.
fn box_outcome(raw: RawEnvironmentOutcome, turn: &mut Turn<'_, Environments>) -> Result<EnvironmentOutcome, Fault> {
    match raw {
        RawEnvironmentOutcome::Passed { summary, steps_run, elapsed_millis, evidence, diff } => {
            let evidence = box_evidence(evidence, turn)?;
            let diff = box_diff(diff, turn)?;

            Ok(EnvironmentOutcome::Passed { summary, steps_run, elapsed_millis, evidence, diff })
        }
        RawEnvironmentOutcome::Failed { reason, steps_run, elapsed_millis, evidence } => {
            let evidence = box_evidence(evidence, turn)?;

            Ok(EnvironmentOutcome::Failed { reason, steps_run, elapsed_millis, evidence })
        }
        RawEnvironmentOutcome::Skipped { reason } => Ok(EnvironmentOutcome::Skipped { reason }),
        RawEnvironmentOutcome::TimedOut { steps_run, elapsed_millis } => {
            Ok(EnvironmentOutcome::TimedOut { steps_run, elapsed_millis })
        }
        RawEnvironmentOutcome::StepBudgetExceeded { steps_run } => {
            Ok(EnvironmentOutcome::StepBudgetExceeded { steps_run })
        }
        RawEnvironmentOutcome::Stalled { steps_run } => Ok(EnvironmentOutcome::Stalled { steps_run }),
        RawEnvironmentOutcome::DuplicateCapability { kind } => Ok(EnvironmentOutcome::DuplicateCapability { kind }),
    }
}

/// Allocates parent `Bytes` blobs for each evidence payload.
fn box_evidence(items: Vec<RawEvidenceItem>, turn: &mut Turn<'_, Environments>) -> Result<Vec<EvidenceItem>, Fault> {
    let mut boxed = Vec::with_capacity(items.len());
    for item in items {
        let Ok(bytes) = turn.put(item.bytes) else {
            return Err(Fault::bare::<NoBlobRoom>());
        };
        boxed.push(EvidenceItem { label: item.label, bytes });
    }

    Ok(boxed)
}

/// Allocates parent `Bytes` blobs for each overlay diff file.
fn box_diff(raw: RawOverlayDiff, turn: &mut Turn<'_, Environments>) -> Result<OverlayDiff, Fault> {
    let mut written = Vec::with_capacity(raw.written.len());
    for file in raw.written {
        let Ok(bytes) = turn.put(file.bytes) else {
            return Err(Fault::bare::<NoBlobRoom>());
        };
        written.push(SeededFile { path: file.path, bytes });
    }

    Ok(OverlayDiff { written, removed: raw.removed })
}

/// Fault emitted when the parent engine has no remaining blob budget to box environment outputs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.env.no_blob_room")]
struct NoBlobRoom;
