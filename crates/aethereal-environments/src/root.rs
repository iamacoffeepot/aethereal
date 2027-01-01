//! The [`Environments`] host root actor declaration (ADR-0006, ADR-0072, ADR-0077).
//!
//! Every build sees [`Environments`] (erased in non-`host` builds via `erase(without = "host")`) so WASM guest actors
//! can declare `depends(Environments)` or `depends(Environments as EnvironmentsProtocol)` and ask [`RunEnvironment`] or
//! [`ListCapabilities`] at `path::<Environments>(())` without linking any host runtime.

use crate::{CapabilityList, EnvironmentResult, EnvironmentSpec, ListCapabilities, RunEnvironment};
use aethereal_actor::{Given, Handle, Held, Reply, actor};
use aethereal_data::{Bound, Plain};
use alloc::collections::{BTreeMap, VecDeque};
#[cfg(feature = "host")]
use {
    crate::host::{EnvRunner, EnvironmentHost, RunCompleted, RunJobContext},
    aethereal_actor::{Answered, Beginning, Fault, Turn},
};

/// Concurrency lane governing which permit pool a child environment consumes (ADR-0077 Phase B).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.env.run_lane")]
pub enum RunLane {
    /// CPU-only universe (no `Render` capability): scheduled against `max_concurrent_cpu`.
    Cpu,
    /// Offscreen GPU universe (`CapabilitySpec::Render`): scheduled against `max_concurrent_gpu` (default `1`).
    Gpu,
}

/// Per-caller round-robin fair queue state for one concurrency lane (CPU or GPU).
#[derive(Debug, Default, Bound)]
#[kind(name = "aether.env.fair_queue")]
pub(crate) struct FairQueue {
    pub(crate) caller_order: VecDeque<u64>,
    pub(crate) caller_queues: BTreeMap<u64, VecDeque<u64>>,
}

/// Startup configuration for [`Environments`].
#[aethereal_data::kind(name = "aether.env.environments_config", erase(without = "host"))]
#[derive(Bound)]
pub struct EnvironmentsConfig {
    /// Host capability registry, shared guest runtime, and clock.
    pub host: Given<EnvironmentHost>,
    /// Maximum number of CPU-only child environments executing concurrently (`0` falls back to
    /// [`DEFAULT_MAX_CONCURRENT_CPU`](crate::DEFAULT_MAX_CONCURRENT_CPU)).
    pub max_concurrent_cpu: u32,
    /// Maximum number of GPU-enabled child environments executing concurrently (`0` falls back to
    /// [`DEFAULT_MAX_CONCURRENT_GPU`](crate::DEFAULT_MAX_CONCURRENT_GPU), which is `1`).
    pub max_concurrent_gpu: u32,
}

/// Host root managing isolated child `Engine` executions behind a capability gate, split CPU and 1-slot GPU
/// concurrency permits, and per-caller round-robin fair scheduling (ADR-0077).
#[aethereal_data::kind(name = "aether.env.environments", erase(without = "host"))]
#[derive(Bound)]
pub struct Environments {
    pub(crate) host: Handle<EnvironmentHost>,
    pub(crate) max_concurrent_cpu: u32,
    pub(crate) max_concurrent_gpu: u32,
    pub(crate) next_id: u64,
    pub(crate) cpu_in_flight: u32,
    pub(crate) gpu_in_flight: u32,
    pub(crate) held: BTreeMap<u64, Held<EnvironmentResult>>,
    pub(crate) pending_specs: BTreeMap<u64, EnvironmentSpec>,
    pub(crate) cpu_queue: FairQueue,
    pub(crate) gpu_queue: FairQueue,
}

#[actor(spawns(EnvRunner), run(with = "host"))]
impl Environments {
    fn begin(config: EnvironmentsConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        Self::handle_begin(config, turn)
    }

    #[request]
    fn run_environment(
        &mut self,
        request: RunEnvironment,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<EnvironmentResult>, Fault> {
        self.handle_run_environment(request, turn)
    }

    #[request]
    fn list_capabilities(&mut self, _: ListCapabilities, turn: &mut Turn<'_, Self>) -> Result<CapabilityList, Fault> {
        self.handle_list_capabilities(turn)
    }

    #[answer]
    fn run_completed(
        &mut self,
        (answered, context): (Answered<RunCompleted>, RunJobContext),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.handle_run_completed(answered, context, turn)
    }
}
