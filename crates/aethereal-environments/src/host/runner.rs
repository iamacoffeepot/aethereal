//! Single-threaded child `Engine` lifecycle, capability gate, offscreen GPU cycle pumping, and deterministic stepping
//! loop shared by one-shot runs and live interactive sessions (ADR-0077).

use super::control::{
    FramesStepped, ModulePublisher, ModulePublisherConfig, PublishOutcome, PublishSink, RenderTarget, VerdictSink,
    VerdictState,
};
use super::jobs::SteppedJobs;
use super::overlay::{OverlayBaseData, OverlayMount, OverlayMountConfig, OverlayTracker};
use super::raw::{
    RawCapabilitySpec, RawEnvironmentOutcome, RawEnvironmentSpec, RawFilesCapability, RawModuleSource, RawOverlayDiff,
};
use super::render::{ActiveRenderRig, OffscreenRenderRig};
use super::{ChildEngineBuilder, ChildWindow, EnvironmentHost, GpuSupport, ProviderError, SeededMount};
use crate::{
    ClockMode, EnvironmentEntry, FilesAccess, MissingCapabilityPolicy, OverlayPersistence, ScenarioConfig, TestControl,
    TestControlConfig,
};
use aethereal_actor::{Bytes, Prepare, ProtocolRef, Render, Seated, Table, Tick, Time, WallTime};
use aethereal_daemons::{Daemons, DaemonsSettings};
use aethereal_data::{ActorId, ActorPath, Kind, KindName, PathSegment, Str, text};
use aethereal_files::{
    Assets, Cache, Code, FileMount, Files, FilesConfig, Mount, MountCapabilities, RegisterMount, Save,
};
use aethereal_library::{Library, LibraryConfig};
use aethereal_substrate::{Clock, Engine, Feed, InlineBlocking, OutsideInbox, root_id};
use core::num::NonZeroUsize;
use std::boxed::Box;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::vec;
use std::vec::Vec;

/// Maximum bootstrap steps allowed while `Library` publishes `spec.modules` before launching the scenario.
const MAX_LIBRARY_BOOTSTRAP_STEPS: u32 = 256;

/// Deterministic 60 Hz frame step duration in nanoseconds used when pumping offscreen GPU cycles.
pub(crate) const FRAME_DELTA_NANOS: u64 = 16_666_667;

/// Wraps `&dyn Clock` so it satisfies `Engine::step`'s `&impl Clock` bound.
pub(crate) struct ClockRef<'a>(pub(crate) &'a dyn Clock);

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
    Render,
    Custom(KindName),
}

impl CapabilityKey {
    fn of(cap: &RawCapabilitySpec) -> Self {
        match cap {
            RawCapabilitySpec::Library => Self::Library,
            RawCapabilitySpec::Daemons => Self::Daemons,
            RawCapabilitySpec::Files(_) => Self::Files,
            RawCapabilitySpec::AudioSilent => Self::AudioSilent,
            RawCapabilitySpec::Render(_) => Self::Render,
            RawCapabilitySpec::Custom { kind, .. } => Self::Custom(kind.clone()),
        }
    }
}

/// Validates `spec.capabilities` upfront against duplicates, invalid render dimensions, and host-vendored providers.
pub fn validate_capabilities(host: &EnvironmentHost, spec: &RawEnvironmentSpec) -> Option<RawEnvironmentOutcome> {
    let mut seen = BTreeSet::new();
    for cap in &spec.capabilities {
        let key = CapabilityKey::of(cap);
        if !seen.insert(key) {
            return Some(RawEnvironmentOutcome::DuplicateCapability { kind: cap.label() });
        }
    }

    for cap in &spec.capabilities {
        if let RawCapabilitySpec::Render(mode) = cap {
            if let Err(reason) = mode.validate() {
                return Some(RawEnvironmentOutcome::Failed {
                    reason,
                    steps_run: 0,
                    elapsed_millis: 0,
                    evidence: Vec::new(),
                    frames: Vec::new(),
                });
            }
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
        MissingCapabilityPolicy::Fail => RawEnvironmentOutcome::Failed {
            reason,
            steps_run: 0,
            elapsed_millis: 0,
            evidence: Vec::new(),
            frames: Vec::new(),
        },
        MissingCapabilityPolicy::Skip => RawEnvironmentOutcome::Skipped { reason },
    }
}

/// Computes elapsed milliseconds since `start_nanos` using the host's monotonic clock.
fn elapsed_millis(clock: &dyn Clock, start_nanos: u64) -> u64 {
    clock.nanos().saturating_sub(start_nanos) / 1_000_000
}

/// Resolved file capability installation plan extracted from `spec.capabilities` (Rule 7: no `Option`).
enum FilesPlan<'a> {
    None,
    Requested(&'a RawFilesCapability),
}

/// Resolved offscreen render installation plan extracted from `spec.capabilities` (Rule 7: no `Option`).
enum RenderPlan {
    None,
    Offscreen { width_pixels: u32, height_pixels: u32 },
}

/// Outcome of pumping one offscreen `(Tick, Prepare, Render)` cycle.
enum CycleStatus {
    Completed,
    Decided,
    TimedOut,
    StepBudgetExceeded,
}

/// Live booted child `Engine` universe shared by one-shot runs and stateful interactive playtest sessions (ADR-0077).
pub(crate) struct ChildUniverse {
    pub(crate) engine: Engine,
    pub(crate) render_rig: ActiveRenderRig,
    pub(crate) tracker: OverlayTracker,
    pub(crate) jobs: Arc<SteppedJobs>,
    pub(crate) verdict_sink: VerdictSink,
    pub(crate) frame_feed: Feed<FramesStepped>,
    pub(crate) outside: Seated,
    pub(crate) outside_inbox: OutsideInbox,
    pub(crate) now: Time,
    pub(crate) wall_time: WallTime,
}

/// Boots one isolated child `Engine` from `spec`, wiring all requested capabilities, publishing `Library` modules if
/// requested, and spawning [`TestControl`] with the scenario actor (ADR-0077).
pub(crate) fn boot_child_universe(
    host: &EnvironmentHost,
    spec: &RawEnvironmentSpec,
    clock: &dyn Clock,
    start_nanos: u64,
) -> Result<ChildUniverse, Box<RawEnvironmentOutcome>> {
    if let Some(rejected) = validate_capabilities(host, spec) {
        return Err(Box::new(rejected));
    }

    let raw_modules = match resolve_modules(host, &spec.modules) {
        Ok(modules) => modules,
        Err(reason) => return Err(Box::new(failed_setup(reason, 0, clock, start_nanos))),
    };

    let mut files_plan = FilesPlan::None;
    let mut render_plan = RenderPlan::None;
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
            RawCapabilitySpec::Render(mode) => match mode.validate() {
                Ok((width_pixels, height_pixels)) => {
                    render_plan = RenderPlan::Offscreen { width_pixels, height_pixels };
                }
                Err(reason) => return Err(Box::new(failed_setup(reason, 0, clock, start_nanos))),
            },
            RawCapabilitySpec::Custom { kind, config } => custom_caps.push((kind, config.as_slice())),
        }
    }

    let cfg = host.inner.runner_config;
    let setup = Engine::new(NonZeroUsize::MIN, cfg.read_limit_bytes, cfg.mail_bytes, cfg.blob_bytes, cfg.max_hops)
        .with_guests(Arc::clone(&host.inner.guests));
    let mut engine = match render_plan {
        RenderPlan::None => setup.ready(),
        RenderPlan::Offscreen { .. } => setup.with_cycle::<(Tick, Prepare, Render)>().ready(),
    };
    engine.set_blocking(Arc::new(InlineBlocking));

    let (render_rig, child_window, render_target) = match render_plan {
        RenderPlan::None => (ActiveRenderRig::Disabled, ChildWindow::None, RenderTarget::Disabled),
        RenderPlan::Offscreen { width_pixels, height_pixels } => {
            let GpuSupport::Shared(shared_gpu) = &host.inner.gpu else {
                return Err(Box::new(missing_outcome(spec.missing_capability, Str::from_static("render"))));
            };
            let drawn_roots = collect_drawn_roots(host, &custom_caps);
            match OffscreenRenderRig::install(&mut engine, shared_gpu, width_pixels, height_pixels, drawn_roots) {
                Ok(rig) => {
                    let initial = rig.initial_window();
                    let window = rig.window_id();
                    let renderer = rig.renderer();
                    (
                        ActiveRenderRig::Offscreen(Box::new(rig)),
                        ChildWindow::Primary(initial),
                        RenderTarget::Offscreen { window, renderer },
                    )
                }
                Err(err) => {
                    return Err(Box::new(provider_error_outcome(err, spec.missing_capability, clock, start_nanos)));
                }
            }
        }
    };

    let tracker = OverlayTracker::new();
    let need_files = !matches!(files_plan, FilesPlan::None) || want_library;
    if need_files {
        let install_result = match files_plan {
            FilesPlan::Requested(files_cap) => install_files(host, &mut engine, files_cap, tracker.clone()),
            FilesPlan::None => install_files(host, &mut engine, &RawFilesCapability::EmptyMemory, tracker.clone()),
        };
        if let Err(err) = install_result {
            return Err(Box::new(provider_error_outcome(err, spec.missing_capability, clock, start_nanos)));
        }
    }

    if want_library {
        let publisher = match engine.publisher() {
            Ok(publisher) => publisher,
            Err(err) => {
                return Err(Box::new(failed_setup(
                    text!("child engine could not acquire Library publisher: {err:?}"),
                    0,
                    clock,
                    start_nanos,
                )));
            }
        };
        if let Err(refused) = engine.add_root::<Library>(&(), LibraryConfig { publisher }) {
            return Err(Box::new(failed_setup(
                text!("child engine could not start Library root: {refused:?}"),
                0,
                clock,
                start_nanos,
            )));
        }
    }

    if want_daemons {
        if let Err(refused) = engine.add_root::<Daemons>(&(), DaemonsSettings::default()) {
            return Err(Box::new(failed_setup(
                text!("child engine could not start Daemons root: {refused:?}"),
                0,
                clock,
                start_nanos,
            )));
        }
    }

    let mut builder = ChildEngineBuilder::new(&mut engine, child_window);
    for (kind, config) in custom_caps {
        let Some(provider) = host.inner.capabilities.get(kind) else {
            return Err(Box::new(missing_outcome(spec.missing_capability, Str::copy_str(kind.as_str()))));
        };
        if let Err(err) = provider.install(config, &mut builder) {
            return Err(Box::new(provider_error_outcome(err, spec.missing_capability, clock, start_nanos)));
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
            Err(reason) => return Err(Box::new(failed_setup(reason, 0, clock, start_nanos))),
        }
    }

    let scenario_config = if spec.scenario_config.is_empty() {
        ScenarioConfig::Empty
    } else {
        match engine.put_blob(spec.scenario_config.clone()) {
            Ok(blob) => ScenarioConfig::Bytes(blob),
            Err(refused) => {
                return Err(Box::new(failed_setup(
                    text!("scenario config blob was refused by child engine: {refused:?}"),
                    0,
                    clock,
                    start_nanos,
                )));
            }
        }
    };

    engine.start();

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
            return Err(Box::new(failed_setup(
                text!("child engine could not start ModulePublisher: {refused:?}"),
                0,
                clock,
                start_nanos,
            )));
        }

        let mut boot_steps: u32 = 0;
        loop {
            match publish_sink.snapshot() {
                PublishOutcome::Published => break,
                PublishOutcome::Failed(reason) => {
                    return Err(Box::new(failed_setup(reason, boot_steps, clock, start_nanos)));
                }
                PublishOutcome::Pending => {}
            }
            if boot_steps >= MAX_LIBRARY_BOOTSTRAP_STEPS {
                return Err(Box::new(failed_setup(
                    text!("Library module bootstrap exceeded {MAX_LIBRARY_BOOTSTRAP_STEPS} steps"),
                    boot_steps,
                    clock,
                    start_nanos,
                )));
            }
            engine.bring();
            let _ = engine.pump_blocking();
            engine.bring();
            if engine.is_idle() {
                if let Some(next_at) = jobs.next_timer_at() {
                    advance_virtual_time(&mut now, &mut wall_time, next_at, &jobs);
                    continue;
                }
                return Err(Box::new(failed_setup(
                    text!("Library module bootstrap stalled before PublishBytes answered"),
                    boot_steps,
                    clock,
                    start_nanos,
                )));
            }
            engine.step(now, wall_time, &ClockRef(clock));
            boot_steps = boot_steps.saturating_add(1);
        }
    }

    let (outside, outside_inbox) = match engine.seat_outside_quiet() {
        Ok(pair) => pair,
        Err(refused) => {
            return Err(Box::new(failed_setup(
                text!("child engine could not seat outside bridge: {refused:?}"),
                0,
                clock,
                start_nanos,
            )));
        }
    };

    let verdict_sink = VerdictSink::new(render_target);
    let given_verdict = engine.hand(verdict_sink.clone());
    let (frame_events, frame_feed) = engine.source::<FramesStepped>();
    match &spec.entry {
        EnvironmentEntry::Scenario(scenario_kind) => {
            if let Err(refused) = engine.add_root::<TestControl>(
                &(),
                TestControlConfig {
                    sink: given_verdict,
                    frame_events,
                    scenario_kind: scenario_kind.clone(),
                    scenario_config,
                    modules: loaded_modules,
                    spawn_from_library: want_library,
                },
            ) {
                return Err(Box::new(failed_setup(
                    text!("child engine could not start TestControl root: {refused:?}"),
                    0,
                    clock,
                    start_nanos,
                )));
            }
        }
        EnvironmentEntry::HostDriven => {}
    }

    Ok(ChildUniverse {
        engine,
        render_rig,
        tracker,
        jobs,
        verdict_sink,
        frame_feed,
        outside,
        outside_inbox,
        now,
        wall_time,
    })
}

/// Drains pending mail, inline blocking actors, and GPU buffer mappings in `universe` until quiescent or `max_steps`.
pub(crate) fn drain_quiescent(universe: &mut ChildUniverse, max_steps: u32, clock: &dyn Clock) -> u32 {
    let mut steps = 0u32;
    while steps < max_steps {
        universe.engine.bring();
        let pumped = universe.engine.pump_blocking();
        universe.engine.bring();
        if !universe.engine.is_idle() {
            universe.engine.step(universe.now, universe.wall_time, &ClockRef(clock));
            steps = steps.saturating_add(1);
            continue;
        }
        if pumped > 0 || universe.engine.blocking_queued() > 0 || !universe.engine.blocking_in_flight().is_empty() {
            continue;
        }
        if universe.render_rig.pump_mappings() > 0 {
            continue;
        }

        break;
    }

    steps
}

/// Steps one 60 Hz frame in an interactive `universe` (pumping a full `(Tick, Prepare, Render)` cycle when GPU
/// rendering is enabled, or advancing virtual time and draining mail when CPU-only).
pub(crate) fn step_interactive_frame(universe: &mut ChildUniverse, max_steps: u32, clock: &dyn Clock) {
    let target = Time::from_nanos(universe.now.nanos().saturating_add(FRAME_DELTA_NANOS));
    advance_virtual_time(&mut universe.now, &mut universe.wall_time, target, &universe.jobs);

    match universe.render_rig {
        ActiveRenderRig::Disabled => {
            let _ = drain_quiescent(universe, max_steps, clock);
        }
        ActiveRenderRig::Offscreen(_) => {
            universe.render_rig.put_frame();
            universe.engine.cycle(universe.now);
            let _ = drain_quiescent(universe, max_steps, clock);
            universe.render_rig.drain_presents();
            let _ = universe.render_rig.pump_mappings();
            let _ = drain_quiescent(universe, max_steps, clock);
        }
    }

    while let Some(advance) = universe.verdict_sink.pop_advance_request() {
        let _ = universe.frame_feed.push(FramesStepped { seq: advance.seq, frames_run: advance.count });
    }
}

/// Runs one isolated child `Engine` synchronously on the current thread (ADR-0077).
pub fn run_environment_sync(
    host: &EnvironmentHost,
    spec: &RawEnvironmentSpec,
    is_cancelled: &dyn Fn() -> bool,
) -> RawEnvironmentOutcome {
    let clock = host.inner.clock.as_ref();
    let start_nanos = clock.nanos();
    let timeout_nanos = u64::from(spec.effective_timeout_millis()).saturating_mul(1_000_000);
    let max_steps = match spec.clock {
        ClockMode::Stepped(budget) => budget.max_steps(),
        ClockMode::Realtime { .. } => crate::DEFAULT_MAX_STEPS,
    };

    let mut universe = match boot_child_universe(host, spec, clock, start_nanos) {
        Ok(universe) => universe,
        Err(outcome) => return *outcome,
    };

    let mut steps_run: u32 = 0;
    loop {
        if universe.verdict_sink.is_decided() {
            return finish_verdict(
                &universe.verdict_sink,
                &universe.tracker,
                spec.persistence,
                steps_run,
                clock,
                start_nanos,
            );
        }
        if is_cancelled() || clock.nanos().saturating_sub(start_nanos) >= timeout_nanos {
            return RawEnvironmentOutcome::TimedOut { steps_run, elapsed_millis: elapsed_millis(clock, start_nanos) };
        }
        if steps_run >= max_steps {
            return RawEnvironmentOutcome::StepBudgetExceeded { steps_run };
        }

        universe.engine.bring();
        let pumped = universe.engine.pump_blocking();
        universe.engine.bring();

        if universe.verdict_sink.is_decided() {
            return finish_verdict(
                &universe.verdict_sink,
                &universe.tracker,
                spec.persistence,
                steps_run,
                clock,
                start_nanos,
            );
        }

        if !universe.engine.is_idle() {
            universe.engine.step(universe.now, universe.wall_time, &ClockRef(clock));
            steps_run = steps_run.saturating_add(1);
            continue;
        }

        if pumped > 0 || universe.engine.blocking_queued() > 0 || !universe.engine.blocking_in_flight().is_empty() {
            continue;
        }

        if universe.render_rig.pump_mappings() > 0 {
            continue;
        }

        if let Some(advance) = universe.verdict_sink.pop_advance_request() {
            for _ in 0..advance.count {
                match pump_offscreen_cycle(
                    &mut universe,
                    &mut steps_run,
                    max_steps,
                    clock,
                    start_nanos,
                    timeout_nanos,
                    is_cancelled,
                ) {
                    CycleStatus::Completed => {}
                    CycleStatus::Decided => {
                        return finish_verdict(
                            &universe.verdict_sink,
                            &universe.tracker,
                            spec.persistence,
                            steps_run,
                            clock,
                            start_nanos,
                        );
                    }
                    CycleStatus::TimedOut => {
                        return RawEnvironmentOutcome::TimedOut {
                            steps_run,
                            elapsed_millis: elapsed_millis(clock, start_nanos),
                        };
                    }
                    CycleStatus::StepBudgetExceeded => {
                        return RawEnvironmentOutcome::StepBudgetExceeded { steps_run };
                    }
                }
            }
            let _ = universe.frame_feed.push(FramesStepped { seq: advance.seq, frames_run: advance.count });
            continue;
        }

        if universe.verdict_sink.take_render_cycle_request() {
            match pump_offscreen_cycle(
                &mut universe,
                &mut steps_run,
                max_steps,
                clock,
                start_nanos,
                timeout_nanos,
                is_cancelled,
            ) {
                CycleStatus::Completed => continue,
                CycleStatus::Decided => {
                    return finish_verdict(
                        &universe.verdict_sink,
                        &universe.tracker,
                        spec.persistence,
                        steps_run,
                        clock,
                        start_nanos,
                    );
                }
                CycleStatus::TimedOut => {
                    return RawEnvironmentOutcome::TimedOut {
                        steps_run,
                        elapsed_millis: elapsed_millis(clock, start_nanos),
                    };
                }
                CycleStatus::StepBudgetExceeded => {
                    return RawEnvironmentOutcome::StepBudgetExceeded { steps_run };
                }
            }
        }

        if let Some(next_at) = universe.jobs.next_timer_at() {
            advance_virtual_time(&mut universe.now, &mut universe.wall_time, next_at, &universe.jobs);
            continue;
        }

        return RawEnvironmentOutcome::Stalled { steps_run };
    }
}

/// Pumps one deterministic 60 Hz `(Tick, Prepare, Render)` cycle against the offscreen render rig, draining blocking
/// turns (`GlyphGenerator`, `MarkGenerator`), `Present` requests, and GPU buffer readback mappings synchronously.
fn pump_offscreen_cycle(
    universe: &mut ChildUniverse,
    steps_run: &mut u32,
    max_steps: u32,
    clock: &dyn Clock,
    start_nanos: u64,
    timeout_nanos: u64,
    is_cancelled: &dyn Fn() -> bool,
) -> CycleStatus {
    let target = Time::from_nanos(universe.now.nanos().saturating_add(FRAME_DELTA_NANOS));
    advance_virtual_time(&mut universe.now, &mut universe.wall_time, target, &universe.jobs);

    universe.render_rig.put_frame();
    universe.engine.cycle(universe.now);

    loop {
        if universe.verdict_sink.is_decided() {
            return CycleStatus::Decided;
        }
        if is_cancelled() || clock.nanos().saturating_sub(start_nanos) >= timeout_nanos {
            return CycleStatus::TimedOut;
        }
        if *steps_run >= max_steps {
            return CycleStatus::StepBudgetExceeded;
        }

        universe.engine.bring();
        let pumped = universe.engine.pump_blocking();
        universe.engine.bring();

        if !universe.engine.is_idle() {
            universe.engine.step(universe.now, universe.wall_time, &ClockRef(clock));
            *steps_run = steps_run.saturating_add(1);
            continue;
        }

        if pumped > 0 || universe.engine.blocking_queued() > 0 || !universe.engine.blocking_in_flight().is_empty() {
            continue;
        }

        if universe.render_rig.pump_mappings() > 0 {
            continue;
        }

        if universe.engine.has_cycled() {
            break;
        }

        break;
    }

    universe.render_rig.drain_presents();
    let _ = universe.render_rig.pump_mappings();

    CycleStatus::Completed
}

/// Collects deterministic drawn root `ActorId`s for `RendererConfig::roots` from all requested custom capability
/// providers plus [`TestControl`] (so both custom UI boards and direct scenario actors are walked on `Frame::Main`).
fn collect_drawn_roots(host: &EnvironmentHost, custom_caps: &[(&KindName, &[u8])]) -> Vec<ActorId> {
    let mut roots = Vec::new();
    for (kind, _) in custom_caps {
        if let Some(provider) = host.inner.capabilities.get(*kind) {
            for root in provider.drawn_roots() {
                if !roots.contains(&root) {
                    roots.push(root);
                }
            }
        }
    }
    let test_control_id = root_id(&PathSegment::new(TestControl::NAME, &()));
    if !roots.contains(&test_control_id) {
        roots.push(test_control_id);
    }

    roots
}

/// Builds a setup-failure [`RawEnvironmentOutcome::Failed`].
fn failed_setup(reason: Str, steps_run: u32, clock: &dyn Clock, start_nanos: u64) -> RawEnvironmentOutcome {
    RawEnvironmentOutcome::Failed {
        reason,
        steps_run,
        elapsed_millis: elapsed_millis(clock, start_nanos),
        evidence: Vec::new(),
        frames: Vec::new(),
    }
}

/// Advances virtual monotonic and wall-clock time to `target` and fires due `Sleep` jobs.
pub(crate) fn advance_virtual_time(now: &mut Time, wall_time: &mut WallTime, target: Time, jobs: &SteppedJobs) {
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
        ProviderError::Failed(reason) => failed_setup(reason, 0, clock, start_nanos),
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
    let (state, evidence, frames) = verdict_sink.snapshot();
    let elapsed_millis = elapsed_millis(clock, start_nanos);
    match state {
        VerdictState::Passed { summary } => {
            let diff = match persistence {
                OverlayPersistence::Discard => RawOverlayDiff::default(),
                OverlayPersistence::ReturnDiff => tracker.snapshot_diff(),
            };
            RawEnvironmentOutcome::Passed { summary, steps_run, elapsed_millis, evidence, frames, diff }
        }
        VerdictState::Failed { reason } => {
            RawEnvironmentOutcome::Failed { reason, steps_run, elapsed_millis, evidence, frames }
        }
        VerdictState::Pending => RawEnvironmentOutcome::Stalled { steps_run },
    }
}
