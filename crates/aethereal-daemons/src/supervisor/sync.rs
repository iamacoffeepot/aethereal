//! Publish-barrier synchronization (`SyncPublish`), engine presets (`ConfigureDaemon`), and recursive transitive
//! dependency startup for [`Daemons`] (ADR-0075).

use super::encode::{PreparedLaunch, is_eligible_singleton_daemon, prepare_launch, singleton_daemon_deps};
use super::graph::plan_startup_waves;
use super::lifecycle::daemon_path;
use crate::root::{Daemons, WaveTick};
use crate::state::{ActiveOp, AfterCascadeStop, PendingSyncPublish, StartWithDepsOp, SyncPublishOp};
use crate::{
    ConfigureDaemon, DaemonConfigured, DaemonEvent, DaemonId, DaemonSpec, DaemonState, StartRefused, StartResult,
    StopMode,
};
use aethereal_actor::{Fault, Guard, Held, Reply, Turn};
use aethereal_data::{ActorPath, KindName, Str, text};
use aethereal_library::{PublishSynced, SyncPublish};
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::vec::Vec;

impl Daemons {
    /// Registers or updates the launch [`DaemonPreset`](crate::DaemonPreset) for `request.kind` at runtime.
    pub(crate) fn handle_configure(&mut self, request: ConfigureDaemon) -> DaemonConfigured {
        self.settings.presets.insert(request.kind, request.preset);

        DaemonConfigured
    }

    /// Builds a singleton [`DaemonSpec`] for `kind` using its configured preset or [`DaemonPreset::default`].
    pub(crate) fn preset_spec(&self, kind: KindName) -> DaemonSpec {
        self.settings.presets.get(&kind).cloned().unwrap_or_default().into_singleton_spec(kind)
    }

    /// Entry point for `Library`'s [`SyncPublish`] barrier forwarded from `Controller`.
    ///
    /// Serializes concurrent `SyncPublish` barriers through `pending_syncs` so waves from one publish settle and fold
    /// into `Table` before the next publish evaluates running daemons.
    pub(crate) fn handle_sync_publish<G: Guard<Self>>(
        &mut self,
        request: SyncPublish,
        turn: &mut Turn<'_, Self, G>,
    ) -> Result<Reply<PublishSynced>, Fault> {
        let (held, later) = turn.hold();
        if self.sync_in_flight {
            self.pending_syncs.push(PendingSyncPublish { number: request.number, kinds: request.kinds, held });
            return Ok(Reply::Later(later));
        }

        self.start_sync_publish(request.number, request.kinds, held, turn)?;

        Ok(Reply::Later(later))
    }

    /// Drains the next queued [`PendingSyncPublish`] once the active barrier completes or rolls back.
    pub(crate) fn drain_pending_syncs<G: Guard<Self>>(&mut self, turn: &mut Turn<'_, Self, G>) -> Result<(), Fault> {
        while !self.sync_in_flight && !self.pending_syncs.is_empty() {
            let next = self.pending_syncs.remove(0);
            self.start_sync_publish(next.number, next.kinds, next.held, turn)?;
        }

        Ok(())
    }

    /// Evaluates `kinds` published in `number`, validates and topologically sorts eligible singleton daemons and any
    /// missing transitive dependencies, spawns wave 0, and schedules confirmation waves before answering `held`.
    fn start_sync_publish<G: Guard<Self>>(
        &mut self,
        number: u64,
        kinds: Vec<KindName>,
        held: Held<PublishSynced>,
        turn: &mut Turn<'_, Self, G>,
    ) -> Result<(), Fault> {
        if !self.settings.autostart {
            self.emit_event(&DaemonEvent::PublishSynced { number }, turn)?;
            turn.answer(held, &PublishSynced::Ready)?;
            return Ok(());
        }

        let mut start_kinds: BTreeSet<KindName> = BTreeSet::new();
        for kind in kinds {
            if self.administratively_stopped.contains(&kind) {
                continue;
            }
            let id = DaemonId::singleton(kind.clone());
            if self.daemons.contains_key(&daemon_path(&id)) {
                continue;
            }
            let Some(head) = turn.head(&kind) else {
                continue;
            };
            if is_eligible_singleton_daemon(&head) {
                start_kinds.insert(kind);
            }
        }

        // Expand missing transitive singleton `parent = Daemons` dependencies of every candidate.
        let mut worklist: Vec<KindName> = start_kinds.iter().cloned().collect();
        while let Some(kind) = worklist.pop() {
            let Some(head) = turn.head(&kind) else {
                continue;
            };
            for dep_kind in singleton_daemon_deps(head.declared()) {
                if start_kinds.contains(&dep_kind) {
                    continue;
                }
                let dep_id = DaemonId::singleton(dep_kind.clone());
                if self.is_running(&dep_id) {
                    continue;
                }
                if self.administratively_stopped.contains(&dep_kind) {
                    turn.answer(
                        held,
                        &PublishSynced::Failed {
                            kind,
                            why: text!("dependency `{dep_kind}` is administratively stopped"),
                        },
                    )?;
                    return Ok(());
                }
                if self.daemons.contains_key(&daemon_path(&dep_id)) {
                    turn.answer(
                        held,
                        &PublishSynced::Failed { kind, why: text!("dependency `{dep_kind}` is not running") },
                    )?;
                    return Ok(());
                }
                let Some(dep_head) = turn.head(&dep_kind) else {
                    turn.answer(held, &PublishSynced::Failed { kind, why: text!("missing dependency `{dep_kind}`") })?;
                    return Ok(());
                };
                if !is_eligible_singleton_daemon(&dep_head) {
                    turn.answer(
                        held,
                        &PublishSynced::Failed { kind, why: text!("ineligible dependency `{dep_kind}`") },
                    )?;
                    return Ok(());
                }
                start_kinds.insert(dep_kind.clone());
                worklist.push(dep_kind);
            }
        }

        if start_kinds.is_empty() {
            self.emit_event(&DaemonEvent::PublishSynced { number }, turn)?;
            turn.answer(held, &PublishSynced::Ready)?;
            return Ok(());
        }

        let mut specs: Vec<DaemonSpec> = Vec::with_capacity(start_kinds.len());
        let mut ids: Vec<DaemonId> = Vec::with_capacity(start_kinds.len());
        let mut prepared_slots: Vec<Option<PreparedLaunch>> = Vec::with_capacity(start_kinds.len());
        let mut graph_nodes: Vec<(DaemonId, Vec<DaemonId>)> = Vec::with_capacity(start_kinds.len());

        for kind in start_kinds {
            let spec = self.preset_spec(kind.clone());
            let prepared = match prepare_launch(&spec, turn) {
                Ok(prepared) => prepared,
                Err(reason) => {
                    turn.answer(held, &PublishSynced::Failed { kind, why: text!("{reason:?}") })?;
                    return Ok(());
                }
            };
            let deps: Vec<DaemonId> = prepared.singleton_deps.iter().cloned().map(DaemonId::singleton).collect();
            ids.push(prepared.id.clone());
            graph_nodes.push((prepared.id.clone(), deps));
            specs.push(spec);
            prepared_slots.push(Some(prepared));
        }

        let waves = match plan_startup_waves(&graph_nodes) {
            Ok(waves) => waves,
            Err(cycle) => {
                let kind = cycle.first().map_or_else(|| KindName::new("aether.daemons"), |id| id.kind.clone());
                turn.answer(held, &PublishSynced::Failed { kind, why: text!("dependency cycle detected") })?;
                return Ok(());
            }
        };

        self.sync_in_flight = true;
        let mut wave_zero_started: Vec<DaemonId> = Vec::new();
        if let Some(wave_zero) = waves.first() {
            for &index in wave_zero {
                let Some(prepared) = prepared_slots[index].take() else {
                    continue;
                };
                match self.spawn_prepared(specs[index].clone(), prepared, turn) {
                    Ok(_) => wave_zero_started.push(ids[index].clone()),
                    Err(reason) => {
                        let started_waves = if wave_zero_started.is_empty() {
                            Vec::new()
                        } else {
                            alloc::vec![wave_zero_started]
                        };
                        let failed_kind = ids[index].kind.clone();
                        return self.fail_sync_publish(held, started_waves, failed_kind, text!("{reason:?}"), turn);
                    }
                }
            }
        }

        let wave_slots: Vec<Vec<u32>> = waves
            .into_iter()
            .map(|wave| wave.into_iter().map(|index| u32::try_from(index).unwrap_or(u32::MAX)).collect())
            .collect();
        let op_id = self.take_op_id();
        self.ops.insert(
            op_id,
            ActiveOp::SyncPublish(SyncPublishOp {
                number,
                held,
                specs,
                ids,
                waves: wave_slots,
                next_wave: 1,
                started_waves: alloc::vec![wave_zero_started],
            }),
        );
        turn.to(turn.me()).send(&WaveTick { op_id })?;

        Ok(())
    }

    /// Advances an active [`SyncPublishOp`] wave-by-wave and confirms post-final-wave liveness before answering
    /// `PublishSynced::Ready`.
    pub(crate) fn advance_sync_publish<G: Guard<Self>>(
        &mut self,
        op_id: u64,
        mut sync: SyncPublishOp,
        turn: &mut Turn<'_, Self, G>,
    ) -> Result<(), Fault> {
        for started_id in sync.started_waves.iter().flatten() {
            if !self.is_running(started_id) {
                let failed_kind = started_id.kind.clone();
                return self.fail_sync_publish(
                    sync.held,
                    sync.started_waves,
                    failed_kind,
                    text!("daemon exited during publish startup"),
                    turn,
                );
            }
        }

        let wave_index = sync.next_wave as usize;
        if let Some(wave) = sync.waves.get(wave_index).cloned() {
            let mut wave_started = Vec::with_capacity(wave.len());
            for slot in wave {
                let index = slot as usize;
                let spec = sync.specs[index].clone();
                let prepared = match prepare_launch(&spec, turn) {
                    Ok(prepared) => prepared,
                    Err(reason) => {
                        if !wave_started.is_empty() {
                            sync.started_waves.push(wave_started);
                        }
                        let failed_kind = sync.ids[index].kind.clone();
                        return self.fail_sync_publish(
                            sync.held,
                            sync.started_waves,
                            failed_kind,
                            text!("{reason:?}"),
                            turn,
                        );
                    }
                };
                match self.spawn_prepared(spec, prepared, turn) {
                    Ok(_) => wave_started.push(sync.ids[index].clone()),
                    Err(reason) => {
                        if !wave_started.is_empty() {
                            sync.started_waves.push(wave_started);
                        }
                        let failed_kind = sync.ids[index].kind.clone();
                        return self.fail_sync_publish(
                            sync.held,
                            sync.started_waves,
                            failed_kind,
                            text!("{reason:?}"),
                            turn,
                        );
                    }
                }
            }
            sync.started_waves.push(wave_started);
            sync.next_wave += 1;
            self.ops.insert(op_id, ActiveOp::SyncPublish(sync));
            turn.to(turn.me()).send(&WaveTick { op_id })?;
            return Ok(());
        }

        // All waves have spawned and survived the post-final-wave confirmation step, so every daemon is live and
        // folded into `Table`.
        self.sync_in_flight = false;
        self.emit_event(&DaemonEvent::PublishSynced { number: sync.number }, turn)?;
        turn.answer(sync.held, &PublishSynced::Ready)?;
        self.drain_pending_syncs(turn)
    }

    /// Rolls back every partial daemon started in a failed [`SyncPublishOp`] in reverse wave order before answering
    /// `PublishSynced::Failed`.
    fn fail_sync_publish<G: Guard<Self>>(
        &mut self,
        held: Held<PublishSynced>,
        mut started_waves: Vec<Vec<DaemonId>>,
        kind: KindName,
        why: Str,
        turn: &mut Turn<'_, Self, G>,
    ) -> Result<(), Fault> {
        started_waves.reverse();
        let levels: Vec<Vec<DaemonId>> = started_waves
            .into_iter()
            .map(|wave| wave.into_iter().filter(|id| self.daemons.contains_key(&daemon_path(id))).collect::<Vec<_>>())
            .filter(|wave| !wave.is_empty())
            .collect();
        if levels.is_empty() {
            self.sync_in_flight = false;
            turn.answer(held, &PublishSynced::Failed { kind, why })?;
            return self.drain_pending_syncs(turn);
        }

        self.begin_cascade_stop(
            levels,
            StopMode::Force,
            AfterCascadeStop::RollbackSyncPublish { held, kind, why },
            turn,
        )
    }

    /// Starts `spec` alongside all of its missing transitive singleton `parent = Daemons` dependencies in topological
    /// waves, refusing upfront if any dependency is missing, ineligible, unavailable, or cyclic.
    pub(crate) fn start_with_missing_deps<G: Guard<Self>>(
        &mut self,
        spec: DaemonSpec,
        prepared: PreparedLaunch,
        turn: &mut Turn<'_, Self, G>,
    ) -> Result<Reply<StartResult>, Fault> {
        let mut dep_entries: BTreeMap<KindName, (DaemonSpec, PreparedLaunch)> = BTreeMap::new();
        let mut worklist: Vec<KindName> = prepared.singleton_deps.clone();

        while let Some(dep_kind) = worklist.pop() {
            if dep_kind == spec.kind || dep_entries.contains_key(&dep_kind) {
                continue;
            }
            let dep_id = DaemonId::singleton(dep_kind.clone());
            if self.is_running(&dep_id) {
                continue;
            }
            if let Some(existing) = self.daemons.get(&daemon_path(&dep_id)) {
                if !matches!(existing.state, DaemonState::Faulted { .. }) {
                    return Ok(Reply::Now(StartResult::Refused(StartRefused::MissingDependency(dep_kind))));
                }
            }
            let dep_spec = self.preset_spec(dep_kind.clone());
            let dep_prepared = match prepare_launch(&dep_spec, turn) {
                Ok(dep_prepared) => dep_prepared,
                Err(StartRefused::InvalidConfig(why)) => {
                    return Ok(Reply::Now(StartResult::Refused(StartRefused::InvalidConfig(why))));
                }
                Err(_) => {
                    return Ok(Reply::Now(StartResult::Refused(StartRefused::MissingDependency(dep_kind))));
                }
            };
            for nested in &dep_prepared.singleton_deps {
                worklist.push(nested.clone());
            }
            dep_entries.insert(dep_kind, (dep_spec, dep_prepared));
        }

        let total = dep_entries.len().saturating_add(1);
        let mut specs: Vec<DaemonSpec> = Vec::with_capacity(total);
        let mut ids: Vec<DaemonId> = Vec::with_capacity(total);
        let mut prepared_slots: Vec<Option<PreparedLaunch>> = Vec::with_capacity(total);
        let mut graph_nodes: Vec<(DaemonId, Vec<DaemonId>)> = Vec::with_capacity(total);

        for (_, (dep_spec, dep_prepared)) in dep_entries {
            let deps: Vec<DaemonId> = dep_prepared.singleton_deps.iter().cloned().map(DaemonId::singleton).collect();
            ids.push(dep_prepared.id.clone());
            graph_nodes.push((dep_prepared.id.clone(), deps));
            specs.push(dep_spec);
            prepared_slots.push(Some(dep_prepared));
        }

        let target_index = u32::try_from(specs.len()).unwrap_or(u32::MAX);
        let target_deps: Vec<DaemonId> = prepared.singleton_deps.iter().cloned().map(DaemonId::singleton).collect();
        ids.push(prepared.id.clone());
        graph_nodes.push((prepared.id.clone(), target_deps));
        specs.push(spec);
        prepared_slots.push(Some(prepared));

        let waves = match plan_startup_waves(&graph_nodes) {
            Ok(waves) => waves,
            Err(cycle) => {
                let cycle_kinds = cycle.into_iter().map(|id| id.kind).collect();
                return Ok(Reply::Now(StartResult::Refused(StartRefused::Cycle(cycle_kinds))));
            }
        };

        let mut started_paths: BTreeMap<u32, ActorPath> = BTreeMap::new();
        if let Some(wave_zero) = waves.first() {
            for &index in wave_zero {
                let Some(slot_prepared) = prepared_slots[index].take() else {
                    continue;
                };
                match self.spawn_prepared(specs[index].clone(), slot_prepared, turn) {
                    Ok(path) => {
                        let slot = u32::try_from(index).unwrap_or(u32::MAX);
                        started_paths.insert(slot, path);
                    }
                    Err(reason) => return Ok(Reply::Now(StartResult::Refused(reason))),
                }
            }
        }

        if waves.len() <= 1 {
            return match started_paths.remove(&target_index) {
                Some(path) => Ok(Reply::Now(StartResult::Started { path })),
                None => Ok(Reply::Now(StartResult::Refused(StartRefused::SpawnRefused(text!(
                    "target daemon did not start"
                ))))),
            };
        }

        let (held, later) = turn.hold();
        let wave_slots: Vec<Vec<u32>> = waves
            .into_iter()
            .map(|wave| wave.into_iter().map(|index| u32::try_from(index).unwrap_or(u32::MAX)).collect())
            .collect();
        let op_id = self.take_op_id();
        self.ops.insert(
            op_id,
            ActiveOp::StartWithDeps(StartWithDepsOp {
                target_index,
                held,
                specs,
                ids,
                waves: wave_slots,
                next_wave: 1,
                started_paths,
            }),
        );
        turn.to(turn.me()).send(&WaveTick { op_id })?;

        Ok(Reply::Later(later))
    }

    /// Advances an active [`StartWithDepsOp`] one wave per step until the requested target daemon spawns.
    pub(crate) fn advance_start_with_deps<G: Guard<Self>>(
        &mut self,
        op_id: u64,
        mut op: StartWithDepsOp,
        turn: &mut Turn<'_, Self, G>,
    ) -> Result<(), Fault> {
        let wave_index = op.next_wave as usize;
        let Some(wave) = op.waves.get(wave_index).cloned() else {
            return match op.started_paths.remove(&op.target_index) {
                Some(path) => {
                    turn.answer(op.held, &StartResult::Started { path })?;
                    Ok(())
                }
                None => {
                    turn.answer(
                        op.held,
                        &StartResult::Refused(StartRefused::SpawnRefused(text!("target daemon did not start"))),
                    )?;
                    Ok(())
                }
            };
        };

        for &index in op.started_paths.keys() {
            let prev_id = &op.ids[index as usize];
            if !self.is_running(prev_id) {
                turn.answer(
                    op.held,
                    &StartResult::Refused(StartRefused::BeginFailed(text!(
                        "dependency daemon exited before dependent wave began"
                    ))),
                )?;
                return Ok(());
            }
        }

        for slot in wave {
            let index = slot as usize;
            let spec = op.specs[index].clone();
            let prepared = match prepare_launch(&spec, turn) {
                Ok(prepared) => prepared,
                Err(reason) => {
                    turn.answer(op.held, &StartResult::Refused(reason))?;
                    return Ok(());
                }
            };
            match self.spawn_prepared(spec, prepared, turn) {
                Ok(path) => {
                    op.started_paths.insert(slot, path);
                }
                Err(reason) => {
                    turn.answer(op.held, &StartResult::Refused(reason))?;
                    return Ok(());
                }
            }
        }

        op.next_wave += 1;
        if (op.next_wave as usize) < op.waves.len() {
            self.ops.insert(op_id, ActiveOp::StartWithDeps(op));
            turn.to(turn.me()).send(&WaveTick { op_id })?;
        } else {
            let reply = match op.started_paths.remove(&op.target_index) {
                Some(path) => StartResult::Started { path },
                None => StartResult::Refused(StartRefused::SpawnRefused(text!("target daemon did not start"))),
            };
            turn.answer(op.held, &reply)?;
        }

        Ok(())
    }
}
