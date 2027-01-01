//! Supervisor state machine for [`Daemons`]: launch, multi-wave batches, supervision backoff & circuit breaking,
//! cascade stop/restart, grace timers, forced child termination, and `OutOfDate` reporting (ADR-0075, ADR-0076).

use super::controller::{Controller, ControllerConfig};
use super::encode::{PreparedLaunch, prepare_launch};
use super::graph::{plan_startup_waves, reverse_cascade_levels};
use crate::root::{Daemons, TimerContext, TimerPurpose, WaveTick};
use crate::state::{
    ActiveOp, AfterCascadeStop, BatchOp, CascadeStopOp, RespawnWaveOp, RestartTargetState, ScheduledTimer,
    StopTracking, TrackedDaemon,
};
use crate::{
    BatchRefused, BatchResult, CodeStatus, DaemonEntry, DaemonEvent, DaemonId, DaemonList, DaemonSpec, DaemonState,
    DaemonsSettings, DependencyRestart, HolderSummary, RestartDaemon, RestartPolicy, RestartRefused, RestartResult,
    StartRefused, StartResult, Stop, StopDaemon, StopMode, StopRefused, StopResult, Supervised,
};
use aethereal_actor::{
    Answered, Beginning, Ended, Fault, Guard, How, Level, Refused, Reply, Sleep, Slept, Spawn, Speaks, Subscribers,
    Time, Turn, path,
};
use aethereal_data::{ActorId, ActorPath, Kind, KindName, PathSegment, Str, text};
use aethereal_library::{Library, PublishHook, PublishSynced, RegisterPublishHook};
use alloc::boxed::Box;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::vec::Vec;

impl Daemons {
    /// Initializes [`Daemons`] and spawns its private [`Controller`] child actor.
    pub(crate) fn handle_begin(settings: DaemonsSettings, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let controller = match turn.spawn::<Controller>(&(), ControllerConfig) {
            Ok(controller) => controller,
            Err(refused) => {
                return Err(Fault::new(&StartRefused::SpawnRefused(text!(
                    "failed to spawn Daemons controller: {refused:?}"
                )))?);
            }
        };
        turn.to(path::<Library>(())).send(&RegisterPublishHook { hook: controller.protocol::<PublishHook>() })?;

        Ok(Self {
            settings,
            controller,
            subscribers: Subscribers::new(),
            daemons: BTreeMap::new(),
            generations: BTreeMap::new(),
            administratively_stopped: BTreeSet::new(),
            ops: BTreeMap::new(),
            pending_syncs: Vec::new(),
            sync_in_flight: false,
            waiting_cascade_respawns: BTreeMap::new(),
            next_op: 0,
        })
    }

    /// Lists every tracked daemon, checking live guest blob hashes against `Library` heads for `OutOfDate` status.
    pub(crate) fn handle_list_daemons(&mut self, turn: &mut Turn<'_, Self>) -> Result<DaemonList, Fault> {
        let (list, upgraded_events) = self.snapshot_and_detect_upgrades(turn);
        for event in upgraded_events {
            self.emit_event(&event, turn)?;
        }

        Ok(list)
    }

    /// Registers a subscriber and immediately sends [`DaemonEvent::Snapshot`].
    pub(crate) fn handle_subscribe_daemons(
        &mut self,
        turn: &mut Turn<'_, Self, Speaks<(DaemonEvent,)>>,
    ) -> Result<(), Fault> {
        let subscriber = *turn.from();
        let added = self.subscribers.subscribe(turn, subscriber);
        if !added {
            return Ok(());
        }
        let (list, _) = self.snapshot_and_detect_upgrades(turn);
        turn.to(subscriber).send(&DaemonEvent::Snapshot { daemons: list.daemons })?;

        Ok(())
    }

    /// Starts a single daemon, automatically bringing up any missing transitive singleton `parent = Daemons`
    /// dependencies in earlier topological waves using their configured presets.
    pub(crate) fn handle_start<G: Guard<Self>>(
        &mut self,
        spec: DaemonSpec,
        turn: &mut Turn<'_, Self, G>,
    ) -> Result<Reply<StartResult>, Fault> {
        let prepared = match prepare_launch(&spec, turn) {
            Ok(prepared) => prepared,
            Err(reason) => return Ok(Reply::Now(StartResult::Refused(reason))),
        };
        if let Some(existing) = self.daemons.get(&daemon_path(&prepared.id)) {
            if !matches!(existing.state, DaemonState::Faulted { .. }) {
                return Ok(Reply::Now(StartResult::Refused(StartRefused::AlreadyRunning(prepared.id))));
            }
        }
        if self.first_missing_singleton_dep(&prepared.singleton_deps).is_some() {
            return self.start_with_missing_deps(spec, prepared, turn);
        }

        match self.spawn_prepared(spec, prepared, turn) {
            Ok(path) => Ok(Reply::Now(StartResult::Started { path })),
            Err(reason) => Ok(Reply::Now(StartResult::Refused(reason))),
        }
    }

    /// Validates an entire batch upfront, rejects duplicates/cycles/missing external deps, and spawns wave-by-wave.
    pub(crate) fn handle_start_batch<G: Guard<Self>>(
        &mut self,
        specs: Vec<DaemonSpec>,
        turn: &mut Turn<'_, Self, G>,
    ) -> Result<Reply<BatchResult>, Fault> {
        if specs.is_empty() {
            return Ok(Reply::Now(BatchResult::Started { paths: Vec::new() }));
        }

        let mut prepared_all: Vec<PreparedLaunch> = Vec::with_capacity(specs.len());
        let mut batch_ids: BTreeSet<DaemonId> = BTreeSet::new();

        for spec in &specs {
            let prepared = match prepare_launch(spec, turn) {
                Ok(prepared) => prepared,
                Err(reason) => {
                    return Ok(Reply::Now(BatchResult::Refused(BatchRefused::SpecRefused {
                        daemon: DaemonId::singleton(spec.kind.clone()),
                        reason,
                    })));
                }
            };
            if !batch_ids.insert(prepared.id.clone()) {
                return Ok(Reply::Now(BatchResult::Refused(BatchRefused::Duplicate(prepared.id))));
            }
            if let Some(existing) = self.daemons.get(&daemon_path(&prepared.id)) {
                if !matches!(existing.state, DaemonState::Faulted { .. }) {
                    return Ok(Reply::Now(BatchResult::Refused(BatchRefused::SpecRefused {
                        daemon: prepared.id.clone(),
                        reason: StartRefused::AlreadyRunning(prepared.id),
                    })));
                }
            }
            prepared_all.push(prepared);
        }

        let mut graph_nodes: Vec<(DaemonId, Vec<DaemonId>)> = Vec::with_capacity(specs.len());
        for (spec, prepared) in specs.iter().zip(prepared_all.iter()) {
            let mut deps = Vec::new();
            for dep_kind in &prepared.singleton_deps {
                let dep_id = DaemonId::singleton(dep_kind.clone());
                if !batch_ids.contains(&dep_id) && !self.is_running(&dep_id) {
                    return Ok(Reply::Now(BatchResult::Refused(BatchRefused::SpecRefused {
                        daemon: prepared.id.clone(),
                        reason: StartRefused::MissingDependency(dep_kind.clone()),
                    })));
                }
                deps.push(dep_id);
            }
            for after_id in &spec.after {
                if !batch_ids.contains(after_id) && !self.is_running(after_id) {
                    return Ok(Reply::Now(BatchResult::Refused(BatchRefused::SpecRefused {
                        daemon: prepared.id.clone(),
                        reason: StartRefused::MissingDependency(after_id.kind.clone()),
                    })));
                }
                if !deps.contains(after_id) {
                    deps.push(after_id.clone());
                }
            }
            graph_nodes.push((prepared.id.clone(), deps));
        }

        let waves = match plan_startup_waves(&graph_nodes) {
            Ok(waves) => waves,
            Err(cycle) => return Ok(Reply::Now(BatchResult::Refused(BatchRefused::Cycle(cycle)))),
        };

        let mut started_paths: BTreeMap<u32, ActorPath> = BTreeMap::new();
        let mut prepared_slots: Vec<Option<PreparedLaunch>> = prepared_all.into_iter().map(Some).collect();
        let ids: Vec<DaemonId> = graph_nodes.into_iter().map(|(id, _)| id).collect();

        if let Some(wave_zero) = waves.first() {
            for &index in wave_zero {
                let Some(prepared) = prepared_slots[index].take() else {
                    continue;
                };
                match self.spawn_prepared(specs[index].clone(), prepared, turn) {
                    Ok(path) => {
                        let slot = u32::try_from(index).unwrap_or(u32::MAX);
                        started_paths.insert(slot, path);
                    }
                    Err(reason) => {
                        return Ok(Reply::Now(BatchResult::Refused(BatchRefused::SpecRefused {
                            daemon: ids[index].clone(),
                            reason,
                        })));
                    }
                }
            }
        }

        if waves.len() <= 1 {
            let paths = (0..specs.len())
                .filter_map(|index| started_paths.remove(&u32::try_from(index).unwrap_or(u32::MAX)))
                .collect();
            return Ok(Reply::Now(BatchResult::Started { paths }));
        }

        let (held, later) = turn.hold();
        let op_id = self.take_op_id();
        let u32_waves: Vec<Vec<u32>> = waves
            .into_iter()
            .map(|wave| wave.into_iter().map(|index| u32::try_from(index).unwrap_or(u32::MAX)).collect())
            .collect();
        self.ops.insert(
            op_id,
            ActiveOp::Batch(BatchOp { held, specs, ids, waves: u32_waves, next_wave: 1, started_paths }),
        );
        turn.to(turn.me()).send(&WaveTick { op_id })?;

        Ok(Reply::Later(later))
    }

    /// Stops a tracked daemon under `Unused`, `Cascade`, or `Force`.
    pub(crate) fn handle_stop<G: Guard<Self>>(
        &mut self,
        request: StopDaemon,
        turn: &mut Turn<'_, Self, G>,
    ) -> Result<Reply<StopResult>, Fault> {
        let id = DaemonId { kind: request.kind, key: request.key };
        let Some(entry) = self.daemons.get(&daemon_path(&id)) else {
            return Ok(Reply::Now(StopResult::Refused(StopRefused::NotRunning(id))));
        };
        if entry.stop.is_active() {
            return Ok(Reply::Now(StopResult::Refused(StopRefused::Busy(id))));
        }

        let Some(actor) = entry.actor else {
            if let Some(removed) = self.daemons.remove(&daemon_path(&id)) {
                cancel_timer(removed.timer, turn);
            }
            if id.key.is_none() {
                self.administratively_stopped.insert(id.kind.clone());
            }
            self.emit_event(&DaemonEvent::Stopped { id, clean: true }, turn)?;
            return Ok(Reply::Now(StopResult::Stopped));
        };

        if request.mode == StopMode::Unused {
            let holders = self.live_holders(actor.id(), turn);
            if !holders.is_empty() {
                return Ok(Reply::Now(StopResult::Refused(StopRefused::InUse { holders })));
            }
        }

        let levels = match request.mode {
            StopMode::Unused | StopMode::Force => alloc::vec![alloc::vec![id]],
            StopMode::Cascade => {
                let edges = self.live_dependency_edges(false);
                let computed = reverse_cascade_levels(&id, &edges, true);
                if computed.is_empty() {
                    alloc::vec![alloc::vec![id]]
                } else {
                    computed
                }
            }
        };

        let (held, later) = turn.hold();
        self.begin_cascade_stop(levels, request.mode, AfterCascadeStop::FinishStop { held }, turn)?;

        Ok(Reply::Later(later))
    }

    /// Restarts a tracked daemon, waiting for `Ended(old)` before spawning `new` from `Library`'s latest head.
    pub(crate) fn handle_restart<G: Guard<Self>>(
        &mut self,
        request: RestartDaemon,
        turn: &mut Turn<'_, Self, G>,
    ) -> Result<Reply<RestartResult>, Fault> {
        let id = DaemonId { kind: request.kind, key: request.key };
        let Some(entry) = self.daemons.get(&daemon_path(&id)) else {
            return Ok(Reply::Now(RestartResult::Refused(RestartRefused::NotRunning(id))));
        };
        if entry.stop.is_active() {
            return Ok(Reply::Now(RestartResult::Refused(RestartRefused::Busy(id))));
        }

        let target_spec = entry.spec.clone();
        let old_hash = entry.last_blob_hash;

        let Some(actor) = entry.actor else {
            let prepared = match prepare_launch(&target_spec, turn) {
                Ok(prepared) => prepared,
                Err(reason) => return Ok(Reply::Now(RestartResult::Refused(RestartRefused::RespawnFailed(reason)))),
            };
            if let Some(removed) = self.daemons.remove(&daemon_path(&id)) {
                cancel_timer(removed.timer, turn);
            }
            return match self.spawn_prepared(target_spec, prepared, turn) {
                Ok(path) => Ok(Reply::Now(RestartResult::Restarted { path })),
                Err(reason) => Ok(Reply::Now(RestartResult::Refused(RestartRefused::RespawnFailed(reason)))),
            };
        };

        if request.mode == StopMode::Unused {
            let holders = self.live_holders(actor.id(), turn);
            if !holders.is_empty() {
                return Ok(Reply::Now(RestartResult::Refused(RestartRefused::InUse { holders })));
            }
        }

        let cascade_only = request.mode != StopMode::Cascade;
        let edges = self.live_dependency_edges(cascade_only);
        let mut levels = reverse_cascade_levels(&id, &edges, false);
        let respawn_dependents: Vec<DaemonSpec> = levels
            .iter()
            .flatten()
            .filter_map(|dep_id| self.daemons.get(&daemon_path(dep_id)).map(|tracked| tracked.spec.clone()))
            .collect();
        levels.push(alloc::vec![id.clone()]);

        let (held, later) = turn.hold();
        let after_stop = AfterCascadeStop::RestartTarget(Box::new(RestartTargetState {
            target: id,
            target_spec,
            old_hash,
            held,
            respawn_dependents,
        }));
        self.begin_cascade_stop(levels, request.mode, after_stop, turn)?;

        Ok(Reply::Later(later))
    }

    /// Advances a multi-wave startup batch or cascade-respawn op one step after the previous wave spawned.
    pub(crate) fn handle_wave_tick<G: Guard<Self>>(
        &mut self,
        op_id: u64,
        turn: &mut Turn<'_, Self, G>,
    ) -> Result<(), Fault> {
        let Some(op) = self.ops.remove(&op_id) else {
            return Ok(());
        };
        match op {
            ActiveOp::Batch(mut batch) => {
                let wave_index = batch.next_wave as usize;
                let Some(wave) = batch.waves.get(wave_index).cloned() else {
                    let paths = (0..batch.specs.len())
                        .filter_map(|index| batch.started_paths.remove(&u32::try_from(index).unwrap_or(u32::MAX)))
                        .collect();
                    turn.answer(batch.held, &BatchResult::Started { paths })?;
                    return Ok(());
                };

                for &index in batch.started_paths.keys() {
                    let prev_id = &batch.ids[index as usize];
                    if !self.is_running(prev_id) {
                        let reply = BatchResult::Refused(BatchRefused::SpecRefused {
                            daemon: prev_id.clone(),
                            reason: StartRefused::BeginFailed(text!("daemon exited before dependent wave began")),
                        });
                        turn.answer(batch.held, &reply)?;
                        return Ok(());
                    }
                }

                for slot in wave {
                    let index = slot as usize;
                    let spec = batch.specs[index].clone();
                    let prepared = match prepare_launch(&spec, turn) {
                        Ok(prepared) => prepared,
                        Err(reason) => {
                            let reply = BatchResult::Refused(BatchRefused::SpecRefused {
                                daemon: batch.ids[index].clone(),
                                reason,
                            });
                            turn.answer(batch.held, &reply)?;
                            return Ok(());
                        }
                    };
                    match self.spawn_prepared(spec, prepared, turn) {
                        Ok(path) => {
                            batch.started_paths.insert(slot, path);
                        }
                        Err(reason) => {
                            let reply = BatchResult::Refused(BatchRefused::SpecRefused {
                                daemon: batch.ids[index].clone(),
                                reason,
                            });
                            turn.answer(batch.held, &reply)?;
                            return Ok(());
                        }
                    }
                }

                batch.next_wave += 1;
                if (batch.next_wave as usize) < batch.waves.len() {
                    self.ops.insert(op_id, ActiveOp::Batch(batch));
                    turn.to(turn.me()).send(&WaveTick { op_id })?;
                } else {
                    let paths = (0..batch.specs.len())
                        .filter_map(|index| batch.started_paths.remove(&u32::try_from(index).unwrap_or(u32::MAX)))
                        .collect();
                    turn.answer(batch.held, &BatchResult::Started { paths })?;
                }
            }
            ActiveOp::RespawnWave(mut respawn) => {
                let wave_index = respawn.next_wave as usize;
                let Some(wave) = respawn.waves.get(wave_index).cloned() else {
                    return Ok(());
                };
                for slot in wave {
                    let spec = respawn.specs[slot as usize].clone();
                    match prepare_launch(&spec, turn) {
                        Ok(prepared) => {
                            if let Err(reason) = self.spawn_prepared(spec, prepared, turn) {
                                turn.log(Level::Warn, text!("cascade respawn failed: {reason:?}"));
                            }
                        }
                        Err(reason) => {
                            turn.log(Level::Warn, text!("cascade respawn prepare failed: {reason:?}"));
                        }
                    }
                }
                respawn.next_wave += 1;
                if (respawn.next_wave as usize) < respawn.waves.len() {
                    self.ops.insert(op_id, ActiveOp::RespawnWave(respawn));
                    turn.to(turn.me()).send(&WaveTick { op_id })?;
                }
            }
            ActiveOp::StartWithDeps(start_op) => {
                self.advance_start_with_deps(op_id, start_op, turn)?;
            }
            ActiveOp::SyncPublish(sync_op) => {
                self.advance_sync_publish(op_id, sync_op, turn)?;
            }
            ActiveOp::CascadeStop(stop_op) => {
                self.ops.insert(op_id, ActiveOp::CascadeStop(stop_op));
            }
        }

        Ok(())
    }

    /// Handles backoff respawn and stop-grace timeout timers.
    pub(crate) fn handle_timer_fired(
        &mut self,
        answered: Answered<Slept>,
        context: TimerContext,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if !matches!(answered, Answered::Yes(Slept)) {
            return Ok(());
        }
        let Some(entry) = self.daemons.get_mut(&daemon_path(&context.id)) else {
            return Ok(());
        };
        if entry.timer.generation != context.generation {
            return Ok(());
        }
        entry.timer.job = None;

        match context.purpose {
            TimerPurpose::Backoff => self.handle_backoff_timer(context.id, turn),
            TimerPurpose::StopGrace => self.handle_stop_grace_timer(context.id, turn),
        }
    }

    /// Handles a daemon or subscriber ending.
    pub(crate) fn handle_ended(&mut self, ended: Ended, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.subscribers.ended(&ended);
        let gone = ended.actor().id();
        let Some(id) = self
            .daemons
            .values()
            .find_map(|entry| entry.actor.filter(|actor| actor.id() == gone).map(|_| entry.id.clone()))
        else {
            return Ok(());
        };

        let (clean, reason) = match ended.how() {
            How::Closed => (true, Str::from_static("closed")),
            How::Failed(fault) => (false, text!("{fault}")),
            How::Earlier => (true, Str::from_static("ended")),
        };

        let active_stop = self.daemons.get(&daemon_path(&id)).map(|entry| entry.stop).unwrap_or_default();
        if let StopTracking::Stopping { op_id, .. } = active_stop {
            if let Some(removed) = self.daemons.remove(&daemon_path(&id)) {
                cancel_timer(removed.timer, turn);
            }
            self.emit_event(&DaemonEvent::Stopped { id: id.clone(), clean }, turn)?;
            self.advance_cascade_stop(op_id, &id, turn)?;
            return Ok(());
        }

        let was_unresponsive =
            self.daemons.get(&daemon_path(&id)).is_some_and(|entry| matches!(entry.state, DaemonState::Unresponsive));
        if was_unresponsive {
            if let Some(removed) = self.daemons.remove(&daemon_path(&id)) {
                cancel_timer(removed.timer, turn);
            }
            self.emit_event(&DaemonEvent::Stopped { id, clean }, turn)?;
            return Ok(());
        }

        let restart_policy =
            self.daemons.get(&daemon_path(&id)).map_or(RestartPolicy::Temporary, |entry| entry.spec.restart);
        let should_restart = match restart_policy {
            RestartPolicy::Permanent => true,
            RestartPolicy::Transient => !clean,
            RestartPolicy::Temporary => false,
        };

        if !should_restart {
            if let Some(removed) = self.daemons.remove(&daemon_path(&id)) {
                cancel_timer(removed.timer, turn);
            }
            self.emit_event(&DaemonEvent::Stopped { id, clean }, turn)?;
            return Ok(());
        }

        let now_nanos = turn.now().nanos();
        let window_nanos = self.settings.crash_window_nanos;
        let threshold = self.settings.most_crashes_in_window.max(1) as usize;

        let (tripped, crashes, attempt, next_at_nanos, generation) = {
            let Some(entry) = self.daemons.get_mut(&daemon_path(&id)) else {
                return Ok(());
            };
            entry.actor = None;
            entry.recent_crashes_nanos.retain(|&timestamp| now_nanos.saturating_sub(timestamp) <= window_nanos);
            entry.recent_crashes_nanos.push(now_nanos);
            entry.crashes = entry.crashes.saturating_add(1);
            entry.timer.generation = entry.timer.generation.saturating_add(1);

            if entry.recent_crashes_nanos.len() >= threshold {
                entry.state = DaemonState::Faulted { crashes: entry.crashes, reason: reason.clone() };
                (true, entry.crashes, 0, 0, entry.timer.generation)
            } else {
                let attempt = u32::try_from(entry.recent_crashes_nanos.len()).unwrap_or(u32::MAX);
                let shift = attempt.saturating_sub(1).min(30);
                let delay =
                    self.settings.base_backoff_nanos.saturating_mul(1u64 << shift).min(self.settings.max_backoff_nanos);
                let next_at = now_nanos.saturating_add(delay);
                entry.state = DaemonState::Backoff { attempt, next_at_nanos: next_at };
                (false, entry.crashes, attempt, next_at, entry.timer.generation)
            }
        };

        if tripped {
            self.emit_event(&DaemonEvent::Faulted { id, crashes, reason }, turn)?;
            return Ok(());
        }

        self.emit_event(&DaemonEvent::Restarting { id: id.clone(), attempt, next_at_nanos }, turn)?;
        let context = TimerContext { id: id.clone(), generation, purpose: TimerPurpose::Backoff };
        let job_id = turn.run(&Sleep { until: Time::from_nanos(next_at_nanos) }, &context)?;
        if let Some(entry) = self.daemons.get_mut(&daemon_path(&id)) {
            if let Some(old_job) = entry.timer.job.replace(job_id) {
                turn.cancel(old_job);
            }
        }

        if id.key.is_none() {
            let edges = self.live_dependency_edges(true);
            let levels = reverse_cascade_levels(&id, &edges, false);
            if !levels.is_empty() {
                let respawn_dependents: Vec<DaemonSpec> = levels
                    .iter()
                    .flatten()
                    .filter_map(|dep_id| self.daemons.get(&daemon_path(dep_id)).map(|tracked| tracked.spec.clone()))
                    .collect();
                let after = AfterCascadeStop::WaitForDependency { dependency: id.kind, respawn_dependents };
                self.begin_cascade_stop(levels, StopMode::Cascade, after, turn)?;
            }
        }

        Ok(())
    }

    /// Respawns a daemon whose exponential backoff timer just expired.
    fn handle_backoff_timer(&mut self, id: DaemonId, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(entry) = self.daemons.get(&daemon_path(&id)) else {
            return Ok(());
        };
        if !matches!(entry.state, DaemonState::Backoff { .. }) {
            return Ok(());
        }
        let spec = entry.spec.clone();
        let prev_crashes = entry.crashes;
        let prev_recent = entry.recent_crashes_nanos.clone();

        let prepared = match prepare_launch(&spec, turn) {
            Ok(prepared) => prepared,
            Err(reason) => {
                let reason_text = text!("{reason:?}");
                if let Some(entry) = self.daemons.get_mut(&daemon_path(&id)) {
                    entry.state = DaemonState::Faulted { crashes: prev_crashes, reason: reason_text.clone() };
                }
                self.emit_event(&DaemonEvent::Faulted { id, crashes: prev_crashes, reason: reason_text }, turn)?;
                return Ok(());
            }
        };

        let is_singleton = id.key.is_none();
        let kind = id.kind.clone();
        match self.spawn_prepared_preserving_history(spec, prepared, prev_crashes, prev_recent.clone(), turn) {
            Ok(_path) => {
                if is_singleton {
                    if let Some(dependents) = self.waiting_cascade_respawns.remove(&kind) {
                        self.schedule_respawn_waves(dependents, turn)?;
                    }
                }
            }
            Err(reason) => {
                let now_nanos = turn.now().nanos();
                let window_nanos = self.settings.crash_window_nanos;
                let threshold = self.settings.most_crashes_in_window.max(1) as usize;
                let reason_text = text!("{reason:?}");

                let mut recent = prev_recent;
                recent.retain(|&timestamp| now_nanos.saturating_sub(timestamp) <= window_nanos);
                recent.push(now_nanos);
                let crashes = prev_crashes.saturating_add(1);

                if recent.len() >= threshold {
                    if let Some(entry) = self.daemons.get_mut(&daemon_path(&id)) {
                        entry.crashes = crashes;
                        entry.recent_crashes_nanos = recent;
                        entry.state = DaemonState::Faulted { crashes, reason: reason_text.clone() };
                    }
                    self.emit_event(&DaemonEvent::Faulted { id, crashes, reason: reason_text }, turn)?;
                } else {
                    let attempt = u32::try_from(recent.len()).unwrap_or(u32::MAX);
                    let shift = attempt.saturating_sub(1).min(30);
                    let delay = self
                        .settings
                        .base_backoff_nanos
                        .saturating_mul(1u64 << shift)
                        .min(self.settings.max_backoff_nanos);
                    let next_at_nanos = now_nanos.saturating_add(delay);
                    let generation = if let Some(entry) = self.daemons.get_mut(&daemon_path(&id)) {
                        entry.crashes = crashes;
                        entry.recent_crashes_nanos = recent;
                        entry.timer.generation = entry.timer.generation.saturating_add(1);
                        entry.state = DaemonState::Backoff { attempt, next_at_nanos };
                        entry.timer.generation
                    } else {
                        return Ok(());
                    };
                    self.emit_event(&DaemonEvent::Restarting { id: id.clone(), attempt, next_at_nanos }, turn)?;
                    let context = TimerContext { id: id.clone(), generation, purpose: TimerPurpose::Backoff };
                    let job_id = turn.run(&Sleep { until: Time::from_nanos(next_at_nanos) }, &context)?;
                    if let Some(entry) = self.daemons.get_mut(&daemon_path(&id)) {
                        if let Some(old_job) = entry.timer.job.replace(job_id) {
                            turn.cancel(old_job);
                        }
                    }
                }
            }
        }

        Ok(())
    }

    /// Handles a stop-grace deadline expiring while a daemon is still `Stopping`.
    fn handle_stop_grace_timer(&mut self, id: DaemonId, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(entry) = self.daemons.get(&daemon_path(&id)) else {
            return Ok(());
        };
        if !matches!(entry.state, DaemonState::Stopping) {
            return Ok(());
        }
        let Some(actor) = entry.actor else {
            return Ok(());
        };
        let (op_id, mode) = match entry.stop {
            StopTracking::Stopping { op_id, mode } => (Some(op_id), mode),
            StopTracking::Idle => (None, StopMode::Unused),
        };

        if mode == StopMode::Force {
            let _ = turn.terminate_child(actor);
            return Ok(());
        }

        if let Some(entry) = self.daemons.get_mut(&daemon_path(&id)) {
            entry.state = DaemonState::Unresponsive;
            entry.stop = StopTracking::Idle;
        }
        self.emit_event(&DaemonEvent::Unresponsive { id: id.clone() }, turn)?;

        if let Some(op_id) = op_id {
            if let Some(ActiveOp::CascadeStop(stop_op)) = self.ops.remove(&op_id) {
                for remaining in &stop_op.waiting_in_level {
                    if let Some(entry) = self.daemons.get_mut(&daemon_path(remaining)) {
                        if matches!(entry.stop, StopTracking::Stopping { op_id: active, .. } if active == op_id) {
                            entry.stop = StopTracking::Idle;
                        }
                    }
                }
                match stop_op.after_stop {
                    AfterCascadeStop::FinishStop { held } => {
                        turn.answer(held, &StopResult::Unresponsive)?;
                    }
                    AfterCascadeStop::RestartTarget(state) => {
                        turn.answer(state.held, &RestartResult::Refused(RestartRefused::Unresponsive(id)))?;
                    }
                    AfterCascadeStop::WaitForDependency { .. } => {}
                    AfterCascadeStop::RollbackSyncPublish { held, kind, why } => {
                        self.sync_in_flight = false;
                        turn.answer(held, &PublishSynced::Failed { kind, why })?;
                        self.drain_pending_syncs(turn)?;
                    }
                }
            }
        }

        Ok(())
    }

    /// Starts a single-level or multi-level reverse-topological stop sequence.
    pub(super) fn begin_cascade_stop<G: Guard<Self>>(
        &mut self,
        levels: Vec<Vec<DaemonId>>,
        mode: StopMode,
        after_stop: AfterCascadeStop,
        turn: &mut Turn<'_, Self, G>,
    ) -> Result<(), Fault> {
        let op_id = self.take_op_id();
        let stop_op = CascadeStopOp { levels, current_level: 0, waiting_in_level: Vec::new(), mode, after_stop };
        self.ops.insert(op_id, ActiveOp::CascadeStop(stop_op));
        self.start_cascade_level(op_id, turn)
    }

    /// Sends `Stop` and starts grace timers for every live daemon in the current level of `op_id`.
    fn start_cascade_level<G: Guard<Self>>(&mut self, op_id: u64, turn: &mut Turn<'_, Self, G>) -> Result<(), Fault> {
        loop {
            let Some(ActiveOp::CascadeStop(stop_op)) = self.ops.get_mut(&op_id) else {
                return Ok(());
            };
            let level_index = stop_op.current_level as usize;
            let Some(level) = stop_op.levels.get(level_index).cloned() else {
                let Some(ActiveOp::CascadeStop(finished)) = self.ops.remove(&op_id) else {
                    return Ok(());
                };
                return self.finish_cascade_stop(finished, turn);
            };
            let mode = stop_op.mode;

            let mut waiting = Vec::new();
            for id in level {
                let Some(entry) = self.daemons.get_mut(&daemon_path(&id)) else {
                    continue;
                };
                let Some(actor) = entry.actor else {
                    if let Some(removed) = self.daemons.remove(&daemon_path(&id)) {
                        cancel_timer(removed.timer, turn);
                    }
                    continue;
                };
                entry.state = DaemonState::Stopping;
                entry.stop = StopTracking::Stopping { op_id, mode };
                entry.timer.generation = entry.timer.generation.saturating_add(1);
                let generation = entry.timer.generation;
                let grace_nanos = entry.spec.stop_grace_nanos;
                if let Some(old_job) = entry.timer.job.take() {
                    turn.cancel(old_job);
                }

                turn.to(actor).send(&Stop)?;
                let deadline = Time::from_nanos(turn.now().nanos().saturating_add(grace_nanos));
                let context = TimerContext { id: id.clone(), generation, purpose: TimerPurpose::StopGrace };
                let job_id = turn.run(&Sleep { until: deadline }, &context)?;
                entry.timer.job = Some(job_id);
                waiting.push(id);
            }

            if waiting.is_empty() {
                if let Some(ActiveOp::CascadeStop(stop_op)) = self.ops.get_mut(&op_id) {
                    stop_op.current_level += 1;
                }
                continue;
            }
            if let Some(ActiveOp::CascadeStop(stop_op)) = self.ops.get_mut(&op_id) {
                stop_op.waiting_in_level = waiting;
            }
            return Ok(());
        }
    }

    /// Marks `ended_id` complete within `op_id`'s current level and advances to the next level when done.
    fn advance_cascade_stop<G: Guard<Self>>(
        &mut self,
        op_id: u64,
        ended_id: &DaemonId,
        turn: &mut Turn<'_, Self, G>,
    ) -> Result<(), Fault> {
        let level_done = {
            let Some(ActiveOp::CascadeStop(stop_op)) = self.ops.get_mut(&op_id) else {
                return Ok(());
            };
            stop_op.waiting_in_level.retain(|id| id != ended_id);
            if stop_op.waiting_in_level.is_empty() {
                stop_op.current_level += 1;
                true
            } else {
                false
            }
        };

        if level_done {
            self.start_cascade_level(op_id, turn)?;
        }

        Ok(())
    }

    /// Completes a finished [`CascadeStopOp`] by answering `StopResult`, respawning for `RestartDaemon`, or queuing
    /// cascade-dependents to respawn once their dependency returns.
    fn finish_cascade_stop<G: Guard<Self>>(
        &mut self,
        finished: CascadeStopOp,
        turn: &mut Turn<'_, Self, G>,
    ) -> Result<(), Fault> {
        let stopped_levels = finished.levels;
        match finished.after_stop {
            AfterCascadeStop::FinishStop { held } => {
                for id in stopped_levels.iter().flatten() {
                    if id.key.is_none() {
                        self.administratively_stopped.insert(id.kind.clone());
                    }
                }
                turn.answer(held, &StopResult::Stopped)?;
            }
            AfterCascadeStop::RestartTarget(state) => {
                let RestartTargetState { target, target_spec, old_hash, held, respawn_dependents } = *state;
                let prepared = match prepare_launch(&target_spec, turn) {
                    Ok(prepared) => prepared,
                    Err(reason) => {
                        turn.answer(held, &RestartResult::Refused(RestartRefused::RespawnFailed(reason)))?;
                        return Ok(());
                    }
                };
                let new_hash = prepared.blob_hash;
                match self.spawn_prepared(target_spec, prepared, turn) {
                    Ok(path) => {
                        if let Some(prev) = old_hash {
                            if prev != new_hash {
                                self.emit_event(
                                    &DaemonEvent::Upgraded { id: target, running: prev, head: new_hash },
                                    turn,
                                )?;
                            }
                        }
                        turn.answer(held, &RestartResult::Restarted { path })?;
                        if !respawn_dependents.is_empty() {
                            self.schedule_respawn_waves(respawn_dependents, turn)?;
                        }
                    }
                    Err(reason) => {
                        turn.answer(held, &RestartResult::Refused(RestartRefused::RespawnFailed(reason)))?;
                    }
                }
            }
            AfterCascadeStop::WaitForDependency { dependency, respawn_dependents } => {
                let dep_id = DaemonId::singleton(dependency.clone());
                if self.is_running(&dep_id) {
                    self.schedule_respawn_waves(respawn_dependents, turn)?;
                } else {
                    self.waiting_cascade_respawns.entry(dependency).or_default().extend(respawn_dependents);
                }
            }
            AfterCascadeStop::RollbackSyncPublish { held, kind, why } => {
                self.sync_in_flight = false;
                turn.answer(held, &PublishSynced::Failed { kind, why })?;
                self.drain_pending_syncs(turn)?;
            }
        }

        Ok(())
    }

    /// Schedules forward-DAG wave respawns for cascade-stopped dependents on the next step (after `Table` folds in the
    /// restarted dependency).
    fn schedule_respawn_waves<G: Guard<Self>>(
        &mut self,
        specs: Vec<DaemonSpec>,
        turn: &mut Turn<'_, Self, G>,
    ) -> Result<(), Fault> {
        if specs.is_empty() {
            return Ok(());
        }
        let mut graph_nodes = Vec::with_capacity(specs.len());
        let mut valid_specs = Vec::with_capacity(specs.len());
        for spec in specs {
            if let Ok(prepared) = prepare_launch(&spec, turn) {
                let mut deps: Vec<DaemonId> =
                    prepared.singleton_deps.iter().cloned().map(DaemonId::singleton).collect();
                for after_id in &spec.after {
                    if !deps.contains(after_id) {
                        deps.push(after_id.clone());
                    }
                }
                graph_nodes.push((prepared.id, deps));
                valid_specs.push(spec);
            }
        }
        if valid_specs.is_empty() {
            return Ok(());
        }
        let waves = match plan_startup_waves(&graph_nodes) {
            Ok(waves) => waves
                .into_iter()
                .map(|wave| wave.into_iter().map(|index| u32::try_from(index).unwrap_or(u32::MAX)).collect())
                .collect(),
            Err(_) => alloc::vec![(0..u32::try_from(valid_specs.len()).unwrap_or(u32::MAX)).collect()],
        };
        let op_id = self.take_op_id();
        self.ops.insert(op_id, ActiveOp::RespawnWave(RespawnWaveOp { specs: valid_specs, waves, next_wave: 0 }));
        turn.to(turn.me()).send(&WaveTick { op_id })?;

        Ok(())
    }

    /// Spawns a freshly prepared daemon with zero prior crash history.
    pub(super) fn spawn_prepared<G: Guard<Self>>(
        &mut self,
        spec: DaemonSpec,
        prepared: PreparedLaunch,
        turn: &mut Turn<'_, Self, G>,
    ) -> Result<ActorPath, StartRefused> {
        self.spawn_prepared_preserving_history(spec, prepared, 0, Vec::new(), turn)
    }

    /// Spawns `prepared` via `turn.spawn_named_raw` (which allocates the next monotonic ADR-0076 `Generation` and
    /// binds the logical path), watches the concrete generation, inserts its entry, and emits `DaemonEvent::Started`.
    fn spawn_prepared_preserving_history<G: Guard<Self>>(
        &mut self,
        spec: DaemonSpec,
        prepared: PreparedLaunch,
        crashes: u32,
        recent_crashes_nanos: Vec<u64>,
        turn: &mut Turn<'_, Self, G>,
    ) -> Result<ActorPath, StartRefused> {
        let segment = match &prepared.key {
            None => PathSegment::new(spec.kind.clone(), &()),
            Some(key) => PathSegment::instanced(spec.kind.clone(), key.clone()),
        };
        let path = turn
            .path()
            .child(&segment)
            .map_err(|_| StartRefused::SpawnRefused(text!("daemon path exceeds maximum depth")))?;

        let actor = turn
            .spawn_named_raw::<Supervised>(&spec.kind, prepared.key.as_ref(), &prepared.config_bytes)
            .map_err(|refused| map_refused(&spec.kind, &refused))?;
        turn.watch(actor);

        let generation = {
            let counter = self.generations.entry(path.clone()).or_insert(0);
            let current = *counter;
            *counter = counter.saturating_add(1);
            current
        };
        let id = prepared.id;
        let entry = TrackedDaemon {
            id: id.clone(),
            spec,
            path: path.clone(),
            singleton_deps: prepared.singleton_deps,
            actor: Some(actor),
            state: DaemonState::Running,
            generation,
            crashes,
            recent_crashes_nanos,
            timer: ScheduledTimer::default(),
            last_blob_hash: Some(prepared.blob_hash),
            stop: StopTracking::Idle,
        };
        if id.key.is_none() {
            self.administratively_stopped.remove(&id.kind);
        }
        if let Some(previous) = self.daemons.insert(path.clone(), entry) {
            cancel_timer(previous.timer, turn);
        }

        if let Err(error) = self.emit_event(&DaemonEvent::Started { id, path: path.clone() }, turn) {
            turn.log(Level::Warn, text!("failed to emit DaemonEvent::Started: {error:?}"));
        }

        Ok(path)
    }

    /// Builds a [`DaemonList`] snapshot and notes any in-place ADR-0054 guest upgrades since the last check.
    fn snapshot_and_detect_upgrades<G: Guard<Self>>(
        &mut self,
        turn: &Turn<'_, Self, G>,
    ) -> (DaemonList, Vec<DaemonEvent>) {
        let me = turn.me().id();
        let mut entries = Vec::with_capacity(self.daemons.len());
        let mut upgraded = Vec::new();

        for entry in self.daemons.values_mut() {
            let holders = match entry.actor {
                Some(actor) => live_holders_excluding(actor.id(), me, turn),
                None => Vec::new(),
            };
            let code_status = match entry.actor {
                Some(actor) => {
                    let mut running_blob = None;
                    turn.guests_of(&entry.id.kind, |guest| {
                        if guest.id == actor.id() {
                            running_blob = Some(guest.blob);
                        }
                    });
                    let running_hash = running_blob.and_then(|blob| turn.blob_hash(blob));
                    let head_hash = turn.head(&entry.id.kind).map(|head| head.hash());

                    match (running_hash, head_hash) {
                        (Some(running), Some(head)) if running != head => {
                            CodeStatus::OutOfDate { running, head, pinned_by: holders.clone() }
                        }
                        (Some(running), Some(head)) => {
                            if let Some(prev) = entry.last_blob_hash {
                                if prev != running {
                                    upgraded.push(DaemonEvent::Upgraded { id: entry.id.clone(), running: prev, head });
                                }
                            }
                            entry.last_blob_hash = Some(running);
                            CodeStatus::UpToDate
                        }
                        _ => CodeStatus::UpToDate,
                    }
                }
                None => CodeStatus::UpToDate,
            };

            entries.push(DaemonEntry {
                kind: entry.id.kind.clone(),
                key: entry.id.key.clone(),
                path: entry.path.clone(),
                state: entry.state.clone(),
                generation: entry.generation,
                crashes: entry.crashes,
                restart: entry.spec.restart,
                on_dependency_restart: entry.spec.on_dependency_restart,
                dependencies: entry.singleton_deps.clone(),
                code_status,
                holders,
            });
        }

        (DaemonList { daemons: entries }, upgraded)
    }

    /// Returns live actors relying on `target`, excluding `Daemons` itself and the auto-withdrawing `Tools` registry.
    fn live_holders<G: Guard<Self>>(&self, target: ActorId, turn: &Turn<'_, Self, G>) -> Vec<HolderSummary> {
        live_holders_excluding(target, turn.me().id(), turn)
    }

    /// Builds dependency edges across currently tracked daemons (optionally restricting to `DependencyRestart::Cascade`).
    fn live_dependency_edges(&self, cascade_only: bool) -> Vec<(DaemonId, Vec<DaemonId>)> {
        let mut edges = Vec::new();
        for entry in self.daemons.values() {
            if entry.actor.is_none() || entry.stop.is_active() {
                continue;
            }
            if cascade_only && entry.spec.on_dependency_restart != DependencyRestart::Cascade {
                continue;
            }
            let mut deps: Vec<DaemonId> = entry.singleton_deps.iter().cloned().map(DaemonId::singleton).collect();
            for after_id in &entry.spec.after {
                if !deps.contains(after_id) {
                    deps.push(after_id.clone());
                }
            }
            edges.push((entry.id.clone(), deps));
        }

        edges
    }

    /// Returns the first singleton `parent = Daemons` dependency not currently in `DaemonState::Running`.
    fn first_missing_singleton_dep(&self, deps: &[KindName]) -> Option<KindName> {
        deps.iter().find(|dep| !self.is_running(&DaemonId::singleton((*dep).clone()))).cloned()
    }

    /// Whether `id` is currently tracked and in `DaemonState::Running`.
    pub(super) fn is_running(&self, id: &DaemonId) -> bool {
        self.daemons.get(&daemon_path(id)).is_some_and(|entry| matches!(entry.state, DaemonState::Running))
    }

    /// Broadcasts `event` to all live [`SubscribeDaemons`] listeners.
    pub(super) fn emit_event<G: Guard<Self>>(
        &self,
        event: &DaemonEvent,
        turn: &mut Turn<'_, Self, G>,
    ) -> Result<(), Fault> {
        turn.to(&self.subscribers).send(event)?;

        Ok(())
    }

    pub(super) const fn take_op_id(&mut self) -> u64 {
        let id = self.next_op;
        self.next_op += 1;
        id
    }
}

/// Cancels any pending `Sleep` job tracked by `timer`.
fn cancel_timer<G: Guard<Daemons>>(timer: ScheduledTimer, turn: &mut Turn<'_, Daemons, G>) {
    if let Some(job_id) = timer.job {
        turn.cancel(job_id);
    }
}

/// Returns every live domain holder of `target` from `turn.holders_of(target)`, filtering out `Daemons` itself
/// (which holds `Supervised` from spawning) and the engine `Tools` registry (which auto-withdraws a daemon's tools on
/// `Ended` and is not a pinning caller).
fn live_holders_excluding<G: Guard<Daemons>>(
    target: ActorId,
    exclude: ActorId,
    turn: &Turn<'_, Daemons, G>,
) -> Vec<HolderSummary> {
    let tools_path = ActorPath::from_root(&PathSegment::new(aethereal_tools::Tools::NAME, &()));
    turn.holders_of(target)
        .into_iter()
        .filter(|(actor_id, path)| *actor_id != exclude && path.as_ref() != Some(&tools_path))
        .map(|(actor, path)| HolderSummary { actor, path })
        .collect()
}

/// Translates an engine [`Refused`] spawn error into a typed [`StartRefused`].
fn map_refused(kind: &KindName, refused: &Refused) -> StartRefused {
    match refused {
        Refused::NoHead => StartRefused::NotPublished(kind.clone()),
        Refused::Unplaced => StartRefused::WrongParent(kind.clone()),
        Refused::Nonconforming => StartRefused::NotSupervised(kind.clone()),
        Refused::KeyTooLong => {
            StartRefused::InvalidKey(text!("key plus generation suffix exceeds 64-byte KeyName limit"))
        }
        Refused::Config => StartRefused::InvalidConfig(text!("encoded config bytes failed schema validation")),
        Refused::Missing(dep) => StartRefused::MissingDependency(dep.clone()),
        Refused::Incompatible(dep) => StartRefused::IncompatibleDependency(dep.clone()),
        Refused::Began(fault) => StartRefused::BeginFailed(text!("{fault}")),
        other => StartRefused::SpawnRefused(text!("{other:?}")),
    }
}

/// Computes the canonical logical [`ActorPath`] beneath [`Daemons`] for `id`.
pub(super) fn daemon_path(id: &DaemonId) -> ActorPath {
    let root = ActorPath::from_root(&PathSegment::new(Daemons::NAME, &()));
    let segment = match &id.key {
        None => PathSegment::new(id.kind.clone(), &()),
        Some(key) => PathSegment::instanced(id.kind.clone(), key.clone()),
    };

    root.child(&segment).unwrap_or(root)
}
