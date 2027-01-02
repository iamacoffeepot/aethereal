//! The [`Daemons`] kernel root actor declaration (ADR-0075, ADR-0076).
//!
//! Every build sees [`Daemons`] (erased to a unit marker in non-`host` builds via `erase(without = "host")`), so WASM
//! guests can depend on `aethereal-daemons` with `default-features = false` to declare
//! `#[actor(parent = Daemons, replaceable)]` and address ambient [`DaemonsQuery`](crate::DaemonsQuery) at
//! `path::<Daemons>(())` without linking any host supervisor runtime.

use crate::state::{ActiveOp, PendingSyncPublish, TrackedDaemon};
use crate::{
    DaemonEvent, DaemonId, DaemonList, DaemonSpec, DaemonsSettings, ListDaemons, SubscribeDaemons, UnsubscribeDaemons,
};
use aethereal_actor::{ActorRef, Speaks, Subscribers, actor};
use aethereal_data::{ActorPath, Bound, KindName, Plain};
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::vec::Vec;
#[cfg(feature = "host")]
use {
    crate::supervisor::controller::{
        ControlConfigure, ControlRestart, ControlStart, ControlStartBatch, ControlStop, ControlSyncPublish, Controller,
    },
    crate::{BatchResult, DaemonConfigured, RestartResult, StartResult, StopResult, Supervised},
    aethereal_actor::{
        Answered, Beginning, Ended, Fault, Reply, Slept, Turn,
        guard::{Child, Itself},
    },
    aethereal_library::{Library, PublishSynced},
};

/// Purpose of a scheduled `Sleep` timer held by [`Daemons`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.daemons.timer_purpose")]
pub enum TimerPurpose {
    /// Exponential backoff wait before automatic crash respawn.
    Backoff,
    /// Graceful shutdown deadline after sending `Stop`.
    StopGrace,
}

/// Correlation context carried by every `Sleep` job scheduled by [`Daemons`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.daemons.timer_context")]
pub struct TimerContext {
    pub id: DaemonId,
    pub generation: u64,
    pub purpose: TimerPurpose,
}

/// Self-sent step barrier advancing a multi-wave startup, publish barrier, or cascade respawn after `Table` folds in
/// the previous wave.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.daemons.wave_tick")]
pub struct WaveTick {
    pub op_id: u64,
}

/// Singleton kernel root supervising dynamic shared replaceable WASM daemons (ADR-0075, ADR-0076).
///
/// Ambient `path::<Daemons>(())` accepts only [`DaemonsQuery`](crate::DaemonsQuery) (`ListDaemons`,
/// `SubscribeDaemons`, and `UnsubscribeDaemons`). Control requests ([`DaemonsControl`](crate::DaemonsControl)) and `Library`'s publish barrier
/// are served by a private child controller whose `ProtocolRef<DaemonsControl>` is handed out by `Daemons::bootstrap`.
///
/// Attempting to send a control request to ambient `path::<Daemons>(())` fails to compile:
///
/// ```compile_fail,E0277
/// use aethereal_actor::{Fault, Turn, actor, path};
/// use aethereal_daemons::{DaemonSpec, Daemons, StartDaemon};
/// use aethereal_data::{KindName, Plain};
///
/// #[derive(Plain)]
/// #[kind(name = "aether.doc.rogue")]
/// struct Rogue;
///
/// #[derive(Plain)]
/// #[kind(name = "aether.doc.rogue_ctx")]
/// struct Ctx;
///
/// #[actor(depends(Daemons))]
/// impl Rogue {
///     fn begin(_: Rogue) -> Result<Self, Fault> {
///         Ok(Self)
///     }
///
///     #[tell]
///     fn try_start(&mut self, _: Rogue, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
///         let spec = DaemonSpec::singleton(KindName::new("aether.doc.target"));
///         turn.to(path::<Daemons>(())).ask(&StartDaemon(spec), &Ctx)?;
///         Ok(())
///     }
/// }
/// ```
#[aethereal_data::kind(name = "aether.daemons", erase(without = "host"))]
#[derive(Bound)]
pub struct Daemons {
    pub(crate) settings: DaemonsSettings,
    pub(crate) controller: ActorRef<Controller>,
    pub(crate) subscribers: Subscribers<(DaemonEvent,)>,
    pub(crate) daemons: BTreeMap<ActorPath, TrackedDaemon>,
    pub(crate) generations: BTreeMap<ActorPath, u64>,
    pub(crate) administratively_stopped: BTreeSet<KindName>,
    pub(crate) ops: BTreeMap<u64, ActiveOp>,
    pub(crate) pending_syncs: Vec<PendingSyncPublish>,
    pub(crate) sync_in_flight: bool,
    pub(crate) waiting_cascade_respawns: BTreeMap<KindName, Vec<DaemonSpec>>,
    pub(crate) next_op: u64,
}

#[actor(depends(Library), spawns(Supervised, Controller), run(with = "host"))]
impl Daemons {
    fn begin(settings: DaemonsSettings, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        Self::handle_begin(settings, turn)
    }

    #[request]
    fn list_daemons(&mut self, _: ListDaemons, turn: &mut Turn<'_, Self>) -> Result<DaemonList, Fault> {
        self.handle_list_daemons(turn)
    }

    #[tell]
    fn subscribe_daemons(
        &mut self,
        _: SubscribeDaemons,
        turn: &mut Turn<'_, Self, Speaks<(DaemonEvent,)>>,
    ) -> Result<(), Fault> {
        self.handle_subscribe_daemons(turn)
    }

    #[tell]
    fn unsubscribe_daemons(&mut self, _: UnsubscribeDaemons, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_unsubscribe_daemons(turn);

        Ok(())
    }

    #[cfg(feature = "host")]
    #[request]
    fn control_start(
        &mut self,
        request: ControlStart,
        turn: &mut Turn<'_, Self, Child<Controller>>,
    ) -> Result<Reply<StartResult>, Fault> {
        self.handle_start(request.0, turn)
    }

    #[cfg(feature = "host")]
    #[request]
    fn control_start_batch(
        &mut self,
        request: ControlStartBatch,
        turn: &mut Turn<'_, Self, Child<Controller>>,
    ) -> Result<Reply<BatchResult>, Fault> {
        self.handle_start_batch(request.0, turn)
    }

    #[cfg(feature = "host")]
    #[request]
    fn control_stop(
        &mut self,
        request: ControlStop,
        turn: &mut Turn<'_, Self, Child<Controller>>,
    ) -> Result<Reply<StopResult>, Fault> {
        self.handle_stop(request.0, turn)
    }

    #[cfg(feature = "host")]
    #[request]
    fn control_restart(
        &mut self,
        request: ControlRestart,
        turn: &mut Turn<'_, Self, Child<Controller>>,
    ) -> Result<Reply<RestartResult>, Fault> {
        self.handle_restart(request.0, turn)
    }

    #[cfg(feature = "host")]
    #[request]
    fn control_configure(
        &mut self,
        request: ControlConfigure,
        _turn: &mut Turn<'_, Self, Child<Controller>>,
    ) -> Result<DaemonConfigured, Fault> {
        Ok(self.handle_configure(request.0))
    }

    #[cfg(feature = "host")]
    #[request]
    fn control_sync_publish(
        &mut self,
        request: ControlSyncPublish,
        turn: &mut Turn<'_, Self, Child<Controller>>,
    ) -> Result<Reply<PublishSynced>, Fault> {
        self.handle_sync_publish(request.0, turn)
    }

    #[cfg(feature = "host")]
    #[tell]
    fn wave_tick(&mut self, tick: WaveTick, turn: &mut Turn<'_, Self, Itself>) -> Result<(), Fault> {
        self.handle_wave_tick(tick.op_id, turn)
    }

    #[answer]
    fn timer_fired(
        &mut self,
        (answered, context): (Answered<Slept>, TimerContext),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.handle_timer_fired(answered, context, turn)
    }

    #[ended]
    fn ended(&mut self, ended: Ended, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_ended(ended, turn)
    }
}
