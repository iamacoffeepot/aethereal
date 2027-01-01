//! Single-threaded child `Engine` lifecycle, capability gate, and deterministic stepping loop (ADR-0077).

use super::control::{ModulePublisher, ModulePublisherConfig, PublishOutcome, PublishSink, VerdictSink, VerdictState};
use super::jobs::SteppedJobs;
use super::overlay::{OverlayBaseData, OverlayMount, OverlayMountConfig, OverlayTracker};
use super::raw::{
    RawCapabilitySpec, RawEnvironmentOutcome, RawEnvironmentSpec, RawFilesCapability, RawModuleSource, RawOverlayDiff,
};
use super::{ChildEngineBuilder, EnvironmentHost, ProviderError, SeededMount};
use crate::{
    ClockMode, FilesAccess, MissingCapabilityPolicy, OverlayPersistence, ScenarioConfig, TestControl, TestControlConfig,
};
use aethereal_actor::{Bytes, ProtocolRef, Table, Time, WallTime};
use aethereal_daemons::{Daemons, DaemonsSettings};
use aethereal_data::{ActorPath, Kind, KindName, Str, text};
use aethereal_files::{
    Assets, Cache, Code, FileMount, Files, FilesConfig, Mount, MountCapabilities, RegisterMount, Save,
};
use aethereal_library::{Library, LibraryConfig};
use aethereal_substrate::{Clock, Engine, InlineBlocking};
use core::num::NonZeroUsize;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::vec;
use std::vec::Vec;

/// Maximum bootstrap steps allowed while `Library` publishes `spec.modules` before launching the scenario.
const MAX_LIBRARY_BOOTSTRAP_STEPS: u32 = 256;

/// Wraps `&dyn Clock` so it satisfies `Engine::step`'s `&impl Clock` bound.
struct ClockRef<'a>(&'a dyn Clock);

impl Clock for ClockRef<'_> {
    fn nanos(&self) -> u64 {
        self.0.nanos()
    }
}

/// Canonical duplicate-detection key for a requested [`RawCapabilitySpec`].
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum CapabilityKey {
    Library,
    Daemons,
    Files,
    AudioSilent,
    Custom(KindName),
}

impl CapabilityKey {
    fn of(cap: &RawCapabilitySpec) -> Self {
        match cap {
            RawCapabilitySpec::Library => Self::Library,
            RawCapabilitySpec::Daemons => Self::Daemons,
            RawCapabilitySpec::Files(_) => Self::Files,
            RawCapabilitySpec::AudioSilent => Self::AudioSilent,
            RawCapabilitySpec::Custom { kind, .. } => Self::Custom(kind.clone()),
        }
    }
}

/// Validates `spec.capabilities` upfront against duplicates and host-vendored providers.
pub fn validate_capabilities(host: &EnvironmentHost, spec: &RawEnvironmentSpec) -> Option<RawEnvironmentOutcome> {
    let mut seen = BTreeSet::new();
    for cap in &spec.capabilities {
        let key = CapabilityKey::of(cap);
        if !seen.insert(key) {
            return Some(RawEnvironmentOutcome::DuplicateCapability { kind: cap.label() });
        }
    }

    for cap in &spec.capabilities {
        if let Err(missing) = host.is_vendored(cap) {
            return Some(missing_outcome(spec.missing_capability, missing));
        }
    }

    None
}

/// Maps a missing host capability to `Failed` or `Skipped` per [`MissingCapabilityPolicy`].
fn missing_outcome(policy: MissingCapabilityPolicy, missing: Str) -> RawEnvironmentOutcome {
    let reason = text!("host does not vendor capability `{missing}`");
    match policy {
        MissingCapabilityPolicy::Fail => {
            RawEnvironmentOutcome::Failed { reason, steps_run: 0, elapsed_millis: 0, evidence: Vec::new() }
        }
        MissingCapabilityPolicy::Skip => RawEnvironmentOutcome::Skipped { reason },
    }
}

/// Computes elapsed milliseconds since `start_nanos` using the host's monotonic clock.
fn elapsed_millis(clock: &dyn Clock, start_nanos: u64) -> u64 {
    clock.nanos().saturating_sub(start_nanos) / 1_000_000
}

/// Resolved capability installation plan extracted from `spec.capabilities` in dependency order.
enum FilesPlan<'a> {
    None,
    Requested(&'a RawFilesCapability),
}

/// Runs one isolated child `Engine` synchronously on the current thread (ADR-0077).
pub fn run_environment_sync(
    host: &EnvironmentHost,
    spec: &RawEnvironmentSpec,
    is_cancelled: &dyn Fn() -> bool,
) -> RawEnvironmentOutcome {
    if let Some(rejected) = validate_capabilities(host, spec) {
        return rejected;
    }

    let clock = host.inner.clock.as_ref();
    let start_nanos = clock.nanos();
    let timeout_nanos = u64::from(spec.effective_timeout_millis()).saturating_mul(1_000_000);
    let max_steps = match spec.clock {
        ClockMode::Stepped(budget) => budget.max_steps(),
        ClockMode::Realtime { .. } => crate::DEFAULT_MAX_STEPS,
    };

    let raw_modules = match resolve_modules(host, &spec.modules) {
        Ok(modules) => modules,
        Err(reason) => {
            return RawEnvironmentOutcome::Failed {
                reason,
                steps_run: 0,
                elapsed_millis: elapsed_millis(clock, start_nanos),
                evidence: Vec::new(),
            };
        }
    };

    let mut files_plan = FilesPlan::None;
    let mut want_library = false;
    let mut want_daemons = false;
    let mut custom_caps: Vec<(&KindName, &[u8])> = Vec::new();
    for cap in &spec.capabilities {
        match cap {
            RawCapabilitySpec::Files(files) => files_plan = FilesPlan::Requested(files),
            RawCapabilitySpec::Library => want_library = true,
            RawCapabilitySpec::Daemons => {
                want_daemons = true;
                want_library = true;
            }
            RawCapabilitySpec::AudioSilent => {}
            RawCapabilitySpec::Custom { kind, config } => custom_caps.push((kind, config.as_slice())),
        }
    }

    let cfg = host.inner.runner_config;
    let mut engine = Engine::new(NonZeroUsize::MIN, cfg.read_limit_bytes, cfg.mail_bytes, cfg.blob_bytes, cfg.max_hops)
        .with_guests(Arc::clone(&host.inner.guests))
        .ready();
    engine.set_blocking(Arc::new(InlineBlocking));

    let tracker = OverlayTracker::new();
    let need_files = !matches!(files_plan, FilesPlan::None) || want_library;
    if need_files {
        let install_result = match files_plan {
            FilesPlan::Requested(files_cap) => install_files(host, &mut engine, files_cap, tracker.clone()),
            FilesPlan::None => install_files(host, &mut engine, &RawFilesCapability::EmptyMemory, tracker.clone()),
        };
        if let Err(err) = install_result {
            return provider_error_outcome(err, spec.missing_capability, clock, start_nanos);
        }
    }

    if want_library {
        let publisher = match engine.publisher() {
            Ok(publisher) => publisher,
            Err(err) => {
                return RawEnvironmentOutcome::Failed {
                    reason: text!("child engine could not acquire Library publisher: {err:?}"),
                    steps_run: 0,
                    elapsed_millis: elapsed_millis(clock, start_nanos),
                    evidence: Vec::new(),
                };
            }
        };
        if let Err(refused) = engine.add_root::<Library>(&(), LibraryConfig { publisher }) {
            return RawEnvironmentOutcome::Failed {
                reason: text!("child engine could not start Library root: {refused:?}"),
                steps_run: 0,
                elapsed_millis: elapsed_millis(clock, start_nanos),
                evidence: Vec::new(),
            };
        }
    }

    if want_daemons {
        if let Err(refused) = engine.add_root::<Daemons>(&(), DaemonsSettings::default()) {
            return RawEnvironmentOutcome::Failed {
                reason: text!("child engine could not start Daemons root: {refused:?}"),
                steps_run: 0,
                elapsed_millis: elapsed_millis(clock, start_nanos),
                evidence: Vec::new(),
            };
        }
    }

    let mut builder = ChildEngineBuilder::new(&mut engine);
    for (kind, config) in custom_caps {
        let Some(provider) = host.inner.capabilities.get(kind) else {
            return missing_outcome(spec.missing_capability, Str::copy_str(kind.as_str()));
        };
        if let Err(err) = provider.install(config, &mut builder) {
            return provider_error_outcome(err, spec.missing_capability, clock, start_nanos);
        }
    }
    let services = Arc::new(builder.into_services());

    let mut now = Time::ZERO;
    let mut wall_time = cfg.initial_wall_time;
    let jobs = Arc::new(SteppedJobs::new(services, now));
    engine.set_jobs(Arc::clone(&jobs) as Arc<dyn aethereal_substrate::Jobs>);

    let mut loaded_modules: Vec<Bytes> = Vec::with_capacity(raw_modules.len());
    for bytes in raw_modules {
        let blob = if want_library {
            engine.put_blob(bytes).map_err(|refused| text!("guest module blob refused: {refused:?}"))
        } else {
            engine.put_code(bytes).map_err(|refused| text!("guest module was refused by child runtime: {refused:?}"))
        };
        match blob {
            Ok(blob) => loaded_modules.push(blob),
            Err(reason) => {
                return RawEnvironmentOutcome::Failed {
                    reason,
                    steps_run: 0,
                    elapsed_millis: elapsed_millis(clock, start_nanos),
                    evidence: Vec::new(),
                };
            }
        }
    }

    let scenario_config = if spec.scenario_config.is_empty() {
        ScenarioConfig::Empty
    } else {
        match engine.put_blob(spec.scenario_config.clone()) {
            Ok(blob) => ScenarioConfig::Bytes(blob),
            Err(refused) => {
                return RawEnvironmentOutcome::Failed {
                    reason: text!("scenario config blob was refused by child engine: {refused:?}"),
                    steps_run: 0,
                    elapsed_millis: elapsed_millis(clock, start_nanos),
                    evidence: Vec::new(),
                };
            }
        }
    };

    engine.start();

    // Let initial roots (`Files`, `Library`, `Daemons`, custom providers) finish startup mail before launching.
    let mut warmup_steps: u32 = 0;
    while warmup_steps < MAX_LIBRARY_BOOTSTRAP_STEPS {
        engine.bring();
        let pumped = engine.pump_blocking();
        engine.bring();
        if !engine.is_idle() {
            engine.step(now, wall_time, &ClockRef(clock));
            warmup_steps = warmup_steps.saturating_add(1);
            continue;
        }
        if pumped > 0 || engine.blocking_queued() > 0 || !engine.blocking_in_flight().is_empty() {
            continue;
        }

        break;
    }

    if want_library {
        let publish_sink = PublishSink::new();
        let given_sink = engine.hand(publish_sink.clone());
        let publish_blobs = loaded_modules.clone();
        if let Err(refused) =
            engine.add_root::<ModulePublisher>(&(), ModulePublisherConfig { modules: publish_blobs, sink: given_sink })
        {
            return RawEnvironmentOutcome::Failed {
                reason: text!("child engine could not start ModulePublisher: {refused:?}"),
                steps_run: 0,
                elapsed_millis: elapsed_millis(clock, start_nanos),
                evidence: Vec::new(),
            };
        }

        let mut boot_steps: u32 = 0;
        loop {
            match publish_sink.snapshot() {
                PublishOutcome::Published => break,
                PublishOutcome::Failed(reason) => {
                    return RawEnvironmentOutcome::Failed {
                        reason,
                        steps_run: boot_steps,
                        elapsed_millis: elapsed_millis(clock, start_nanos),
                        evidence: Vec::new(),
                    };
                }
                PublishOutcome::Pending => {}
            }
            if boot_steps >= MAX_LIBRARY_BOOTSTRAP_STEPS {
                return RawEnvironmentOutcome::Failed {
                    reason: text!("Library module bootstrap exceeded {MAX_LIBRARY_BOOTSTRAP_STEPS} steps"),
                    steps_run: boot_steps,
                    elapsed_millis: elapsed_millis(clock, start_nanos),
                    evidence: Vec::new(),
                };
            }
            engine.bring();
            let _ = engine.pump_blocking();
            engine.bring();
            if engine.is_idle() {
                if let Some(next_at) = jobs.next_timer_at() {
                    advance_virtual_time(&mut now, &mut wall_time, next_at, &jobs);
                    continue;
                }
                return RawEnvironmentOutcome::Failed {
                    reason: text!("Library module bootstrap stalled before PublishBytes answered"),
                    steps_run: boot_steps,
                    elapsed_millis: elapsed_millis(clock, start_nanos),
                    evidence: Vec::new(),
                };
            }
            engine.step(now, wall_time, &ClockRef(clock));
            boot_steps = boot_steps.saturating_add(1);
        }
    }

    let verdict_sink = VerdictSink::new();
    let given_verdict = engine.hand(verdict_sink.clone());
    if let Err(refused) = engine.add_root::<TestControl>(
        &(),
        TestControlConfig {
            sink: given_verdict,
            scenario_kind: spec.scenario_kind.clone(),
            scenario_config,
            modules: loaded_modules,
            spawn_from_library: want_library,
        },
    ) {
        return RawEnvironmentOutcome::Failed {
            reason: text!("child engine could not start TestControl root: {refused:?}"),
            steps_run: 0,
            elapsed_millis: elapsed_millis(clock, start_nanos),
            evidence: Vec::new(),
        };
    }

    let mut steps_run: u32 = 0;
    loop {
        if verdict_sink.is_decided() {
            return finish_verdict(&verdict_sink, &tracker, spec.persistence, steps_run, clock, start_nanos);
        }
        if is_cancelled() || clock.nanos().saturating_sub(start_nanos) >= timeout_nanos {
            return RawEnvironmentOutcome::TimedOut { steps_run, elapsed_millis: elapsed_millis(clock, start_nanos) };
        }
        if steps_run >= max_steps {
            return RawEnvironmentOutcome::StepBudgetExceeded { steps_run };
        }

        engine.bring();
        let pumped = engine.pump_blocking();
        engine.bring();

        if verdict_sink.is_decided() {
            return finish_verdict(&verdict_sink, &tracker, spec.persistence, steps_run, clock, start_nanos);
        }

        if !engine.is_idle() {
            engine.step(now, wall_time, &ClockRef(clock));
            steps_run = steps_run.saturating_add(1);
            continue;
        }

        if pumped > 0 || engine.blocking_queued() > 0 || !engine.blocking_in_flight().is_empty() {
            continue;
        }

        if let Some(next_at) = jobs.next_timer_at() {
            advance_virtual_time(&mut now, &mut wall_time, next_at, &jobs);
            continue;
        }

        return RawEnvironmentOutcome::Stalled { steps_run };
    }
}

/// Advances virtual monotonic and wall-clock time to `target` and fires due `Sleep` jobs.
fn advance_virtual_time(now: &mut Time, wall_time: &mut WallTime, target: Time, jobs: &SteppedJobs) {
    let delta_nanos = target.nanos().saturating_sub(now.nanos());
    *now = target;
    let delta_millis = delta_nanos / 1_000_000;
    *wall_time = WallTime::from_millis(wall_time.millis().saturating_add(delta_millis));

    let _ = jobs.fire_due(*now);
}

/// Resolves all [`RawModuleSource`] entries into raw WebAssembly byte buffers.
fn resolve_modules(host: &EnvironmentHost, sources: &[RawModuleSource]) -> Result<Vec<Vec<u8>>, Str> {
    let mut resolved = Vec::with_capacity(sources.len());
    for source in sources {
        match source {
            RawModuleSource::Inline(bytes) => resolved.push(bytes.clone()),
            RawModuleSource::Digest(digest) => match host.resolve_module_digest(*digest) {
                Ok(bytes) => resolved.push(bytes),
                Err(ProviderError::Failed(why) | ProviderError::MissingCapability(why)) => return Err(why),
            },
        }
    }

    Ok(resolved)
}

/// Installs [`OverlayMount`] and [`Files`] into `engine` for `files_cap`.
fn install_files(
    host: &EnvironmentHost,
    engine: &mut Engine,
    files_cap: &RawFilesCapability,
    tracker: OverlayTracker,
) -> Result<(), ProviderError> {
    let (access, seeded) = match files_cap {
        RawFilesCapability::EmptyMemory => {
            (FilesAccess::WritableOverlay, SeededMount { files: BTreeMap::new(), extra_mounts: Vec::new() })
        }
        RawFilesCapability::SeededFiles { files, access } => {
            (*access, SeededMount::for_mount(Mount::save(), files.clone()))
        }
        RawFilesCapability::HostMount { kind, params, access } => {
            let Some(provider) = host.inner.host_mounts.get(kind) else {
                return Err(ProviderError::MissingCapability(Str::copy_str(kind.as_str())));
            };
            (*access, provider.build_mount(params, *access)?)
        }
    };

    let mut capabilities = OverlayBaseData::default_capabilities(access);
    for extra in &seeded.extra_mounts {
        capabilities.insert(extra.kind, extra.capabilities);
    }

    let base_data = OverlayBaseData { capabilities: capabilities.clone(), files: seeded.files };
    let given_base = engine.hand(base_data);
    let given_tracker = engine.hand(tracker);
    engine
        .add_root::<OverlayMount>(&(), OverlayMountConfig { base: given_base, tracker: given_tracker })
        .map_err(|refused| ProviderError::Failed(text!("could not start OverlayMount root: {refused:?}")))?;

    let Some(seated) = Table::resolve(engine.table(), &ActorPath::new("aether.env.overlay_mount")) else {
        return Err(ProviderError::Failed(text!("OverlayMount root not found in child table")));
    };
    let handler = ProtocolRef::<FileMount>::found(seated);

    let save_caps = capabilities.get(&Save::KEY).copied().unwrap_or(MountCapabilities::WRITTEN);
    let assets_caps = capabilities.get(&Assets::KEY).copied().unwrap_or(MountCapabilities::READ_ONLY);
    let code_caps = capabilities.get(&Code::KEY).copied().unwrap_or(MountCapabilities::LISTED);
    let cache_caps = capabilities.get(&Cache::KEY).copied().unwrap_or(MountCapabilities::WRITTEN);

    let mut registrations = vec![
        RegisterMount::of::<Assets>(assets_caps, handler),
        RegisterMount::of::<Save>(save_caps, handler),
        RegisterMount::of::<Code>(code_caps, handler),
        RegisterMount::of::<Cache>(cache_caps, handler),
    ];
    for extra in seeded.extra_mounts {
        registrations.push(RegisterMount {
            kind: extra.kind,
            name: extra.name,
            schema: extra.schema,
            capabilities: extra.capabilities,
            handler,
        });
    }

    engine
        .add_root::<Files>(&(), FilesConfig::new(registrations))
        .map_err(|refused| ProviderError::Failed(text!("could not start Files root: {refused:?}")))?;

    Ok(())
}

/// Converts a [`ProviderError`] into the appropriate [`RawEnvironmentOutcome`].
fn provider_error_outcome(
    err: ProviderError,
    policy: MissingCapabilityPolicy,
    clock: &dyn Clock,
    start_nanos: u64,
) -> RawEnvironmentOutcome {
    match err {
        ProviderError::MissingCapability(missing) => missing_outcome(policy, missing),
        ProviderError::Failed(reason) => RawEnvironmentOutcome::Failed {
            reason,
            steps_run: 0,
            elapsed_millis: elapsed_millis(clock, start_nanos),
            evidence: Vec::new(),
        },
    }
}

/// Builds the final [`RawEnvironmentOutcome`] once [`VerdictSink`] has decided.
fn finish_verdict(
    verdict_sink: &VerdictSink,
    tracker: &OverlayTracker,
    persistence: OverlayPersistence,
    steps_run: u32,
    clock: &dyn Clock,
    start_nanos: u64,
) -> RawEnvironmentOutcome {
    let (state, evidence) = verdict_sink.snapshot();
    let elapsed_millis = elapsed_millis(clock, start_nanos);
    match state {
        VerdictState::Passed { summary } => {
            let diff = match persistence {
                OverlayPersistence::Discard => RawOverlayDiff::default(),
                OverlayPersistence::ReturnDiff => tracker.snapshot_diff(),
            };
            RawEnvironmentOutcome::Passed { summary, steps_run, elapsed_millis, evidence, diff }
        }
        VerdictState::Failed { reason } => {
            RawEnvironmentOutcome::Failed { reason, steps_run, elapsed_millis, evidence }
        }
        VerdictState::Pending => RawEnvironmentOutcome::Stalled { steps_run },
    }
}
