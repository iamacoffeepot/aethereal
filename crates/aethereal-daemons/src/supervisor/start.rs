//! One start of several daemons, whoever asked for it: `StartDaemon` with the dependencies it was missing, `StartBatch`,
//! or a publish (ADR-0075). They are started in waves, each once the one before has folded into the engine table, and
//! a start refused on the way stops what it had started.

use super::encode::prepare_launch;
use super::lifecycle::daemon_path;
use crate::root::{Daemons, WaveTick};
use crate::state::{ActiveOp, AfterCascadeStop, StartOp, Starter, UndoneStart};
use crate::{BatchRefused, BatchResult, DaemonEvent, DaemonId, DaemonSpec, StartRefused, StartResult, StopMode};
use aethereal_actor::{Fault, Guard, Turn};
use aethereal_data::{KindName, text};
use aethereal_library::PublishSynced;
use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::vec::Vec;

impl Daemons {
    /// Starts `specs`, the daemons `ids`, for `starter`: the first of `waves` now, and each after it a step later.
    pub fn begin_start<G: Guard<Self>>(
        &mut self,
        starter: Starter,
        specs: Vec<DaemonSpec>,
        ids: Vec<DaemonId>,
        waves: Vec<Vec<usize>>,
        turn: &mut Turn<'_, Self, G>,
    ) -> Result<(), Fault> {
        let singletons = ids.iter().filter(|id| id.key.is_none()).map(|id| &id.kind);
        let stopped_before: Vec<KindName> =
            singletons.filter(|kind| self.administratively_stopped.contains(*kind)).cloned().collect();
        let waves = waves
            .into_iter()
            .map(|wave| wave.into_iter().map(|index| u32::try_from(index).unwrap_or(u32::MAX)).collect())
            .collect();
        let op = StartOp { starter, specs, ids, waves, next_wave: 0, started: BTreeMap::new(), stopped_before };
        let op_id = self.take_op_id();

        self.advance_start(op_id, op, turn)
    }

    /// Starts the next wave of `op`, once every daemon it has started is seen to run, and answers its starter after the
    /// last: at once, or a step later for a publish, which answers for daemons that outlived their start.
    pub fn advance_start<G: Guard<Self>>(
        &mut self,
        op_id: u64,
        mut op: StartOp,
        turn: &mut Turn<'_, Self, G>,
    ) -> Result<(), Fault> {
        let ended = op.started.keys().copied().find(|slot| !self.is_running(&op.ids[*slot as usize]));
        if let Some(slot) = ended {
            let reason = StartRefused::BeginFailed(text!("daemon ended before every daemon started with it ran"));
            return self.undo_start(op, slot, reason, turn);
        }

        let Some(wave) = op.waves.get(op.next_wave as usize).cloned() else {
            return self.finish_start(op, turn);
        };
        for slot in wave {
            let spec = op.specs[slot as usize].clone();
            let prepared = prepare_launch(&spec, turn);
            match prepared.and_then(|prepared| self.spawn_prepared(spec, prepared, turn)) {
                Ok(path) => {
                    op.started.insert(slot, path);
                }
                Err(reason) => return self.undo_start(op, slot, reason, turn),
            }
        }
        op.next_wave += 1;

        let is_last = op.next_wave as usize >= op.waves.len();
        let is_publish = matches!(op.starter, Starter::Publish { .. });
        if is_last && !is_publish {
            return self.finish_start(op, turn);
        }
        self.ops.insert(op_id, ActiveOp::Start(op));
        turn.to(turn.me()).send(&WaveTick { op_id })?;

        Ok(())
    }

    /// Answers the starter of `op`, whose every daemon runs.
    fn finish_start<G: Guard<Self>>(&mut self, op: StartOp, turn: &mut Turn<'_, Self, G>) -> Result<(), Fault> {
        let StartOp { starter, mut started, .. } = op;
        match starter {
            Starter::Daemon { held, target } => {
                let answer = started.remove(&target).map_or_else(
                    || StartResult::Refused(StartRefused::SpawnRefused(text!("target daemon did not start"))),
                    |path| StartResult::Started { path },
                );
                turn.answer(held, &answer)?;
            }
            Starter::Batch { held } => {
                turn.answer(held, &BatchResult::Started { paths: started.into_values().collect() })?;
            }
            Starter::Publish { held, number } => {
                self.sync_in_flight = false;
                self.emit_event(&DaemonEvent::PublishSynced { number }, turn)?;
                turn.answer(held, &PublishSynced::Ready)?;
                self.drain_pending_syncs(turn)?;
            }
        }

        Ok(())
    }

    /// Stops every daemon `op` has started, the last wave first, and then tells its starter that the one in `slot` was
    /// refused for `reason`. A daemon that ran before is not `op`'s to stop, and one another request is stopping already
    /// is left to it.
    fn undo_start<G: Guard<Self>>(
        &mut self,
        op: StartOp,
        slot: u32,
        reason: StartRefused,
        turn: &mut Turn<'_, Self, G>,
    ) -> Result<(), Fault> {
        let StartOp { starter, ids, waves, started, stopped_before, .. } = op;
        let is_left = |id: &DaemonId| self.daemons.get(&daemon_path(id)).is_some_and(|entry| !entry.stop.is_active());
        let levels = waves
            .iter()
            .rev()
            .map(|wave| {
                let started = wave.iter().filter(|slot| started.contains_key(slot));
                started.map(|slot| ids[*slot as usize].clone()).filter(is_left).collect()
            })
            .collect();
        let undone = UndoneStart { starter, stopped_before, refused: ids[slot as usize].clone(), reason };

        self.begin_cascade_stop(levels, StopMode::Force, AfterCascadeStop::UndoStart(Box::new(undone)), turn)
    }

    /// Tells the starter of `undone`, whose daemons are stopped again, which was refused and why. A daemon an
    /// administrator had stopped before the start is so again, so no publish starts it.
    pub fn refuse_start<G: Guard<Self>>(
        &mut self,
        undone: UndoneStart,
        turn: &mut Turn<'_, Self, G>,
    ) -> Result<(), Fault> {
        let UndoneStart { starter, stopped_before, refused, reason } = undone;
        self.administratively_stopped.extend(stopped_before);

        match starter {
            Starter::Daemon { held, .. } => turn.answer(held, &StartResult::Refused(reason))?,
            Starter::Batch { held } => {
                let refused = BatchRefused::SpecRefused { daemon: refused, reason };
                turn.answer(held, &BatchResult::Refused(refused))?;
            }
            Starter::Publish { held, .. } => {
                self.sync_in_flight = false;
                turn.answer(held, &PublishSynced::Failed { kind: refused.kind, why: text!("{reason:?}") })?;
                self.drain_pending_syncs(turn)?;
            }
        }

        Ok(())
    }
}
