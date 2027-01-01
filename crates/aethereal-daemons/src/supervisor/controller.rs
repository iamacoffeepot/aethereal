//! Private child actor serving [`DaemonsControl`] and `Library`'s [`PublishHook`](aethereal_library::PublishHook) on
//! behalf of [`Daemons`](crate::Daemons) (ADR-0075).
//!
//! Because `Controller` is crate-private and never exported, ambient paths cannot name it: only actors explicitly
//! handed its `ProtocolRef<DaemonsControl>` from `Daemons::bootstrap`'s `Provides` can control daemons, and only
//! `Library` (handed `ProtocolRef<PublishHook>` by `Daemons::begin`) can invoke the publish barrier.

use crate::{
    BatchResult, ConfigureDaemon, DaemonConfigured, DaemonSpec, Daemons, RestartDaemon, RestartRefused, RestartResult,
    StartBatch, StartDaemon, StartRefused, StartResult, StopDaemon, StopRefused, StopResult,
};
use aethereal_actor::{Answered, Fault, Held, Later, Turn, actor};
use aethereal_data::{Bound, Kind, Plain, text};
use aethereal_library::{PublishSynced, SyncPublish};
use alloc::collections::BTreeMap;
use alloc::vec::Vec;

/// Internal request forwarding [`StartDaemon`] from [`Controller`] to its parent [`Daemons`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.daemons.internal.start")]
pub struct ControlStart(pub DaemonSpec);

/// Internal request forwarding [`StartBatch`] from [`Controller`] to its parent [`Daemons`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.daemons.internal.start_batch")]
pub struct ControlStartBatch(pub Vec<DaemonSpec>);

/// Internal request forwarding [`StopDaemon`] from [`Controller`] to its parent [`Daemons`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.daemons.internal.stop")]
pub struct ControlStop(pub StopDaemon);

/// Internal request forwarding [`RestartDaemon`] from [`Controller`] to its parent [`Daemons`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.daemons.internal.restart")]
pub struct ControlRestart(pub RestartDaemon);

/// Internal request forwarding [`ConfigureDaemon`] from [`Controller`] to its parent [`Daemons`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.daemons.internal.configure")]
pub struct ControlConfigure(pub ConfigureDaemon);

/// Internal request forwarding `Library`'s [`SyncPublish`] barrier from [`Controller`] to its parent [`Daemons`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.daemons.internal.sync_publish")]
pub struct ControlSyncPublish(pub SyncPublish);

/// Context correlating a forwarded [`StartDaemon`] answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.daemons.internal.start_ctx")]
pub struct ForwardStart {
    serial: u64,
}

/// Context correlating a forwarded [`StartBatch`] answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.daemons.internal.batch_ctx")]
pub struct ForwardBatch {
    serial: u64,
}

/// Context correlating a forwarded [`StopDaemon`] answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.daemons.internal.stop_ctx")]
pub struct ForwardStop {
    serial: u64,
}

/// Context correlating a forwarded [`RestartDaemon`] answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.daemons.internal.restart_ctx")]
pub struct ForwardRestart {
    serial: u64,
}

/// Context correlating a forwarded [`ConfigureDaemon`] answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.daemons.internal.configure_ctx")]
pub struct ForwardConfigure {
    serial: u64,
}

/// Context correlating a forwarded [`SyncPublish`] answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.daemons.internal.sync_publish_ctx")]
pub struct ForwardSyncPublish {
    serial: u64,
}

/// Configuration for [`Controller`]: empty unit kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.daemons.controller_config")]
pub struct ControllerConfig;

/// Capability-gated control and publish-barrier endpoint spawned privately beneath [`Daemons`].
#[derive(Bound)]
#[kind(name = "aether.daemons.controller")]
pub struct Controller {
    starts: BTreeMap<u64, Held<StartResult>>,
    batches: BTreeMap<u64, Held<BatchResult>>,
    stops: BTreeMap<u64, Held<StopResult>>,
    restarts: BTreeMap<u64, Held<RestartResult>>,
    configures: BTreeMap<u64, Held<DaemonConfigured>>,
    syncs: BTreeMap<u64, Held<PublishSynced>>,
    next: u64,
}

#[actor(parent = Daemons)]
impl Controller {
    fn begin(_: ControllerConfig) -> Result<Self, Fault> {
        Ok(Self {
            starts: BTreeMap::new(),
            batches: BTreeMap::new(),
            stops: BTreeMap::new(),
            restarts: BTreeMap::new(),
            configures: BTreeMap::new(),
            syncs: BTreeMap::new(),
            next: 0,
        })
    }

    #[request]
    fn start_daemon(&mut self, request: StartDaemon, turn: &mut Turn<'_, Self>) -> Result<Later<StartResult>, Fault> {
        let (held, later) = turn.hold();
        let serial = self.take_serial();
        self.starts.insert(serial, held);
        turn.to(turn.parent()).ask(&ControlStart(request.0), &ForwardStart { serial })?;

        Ok(later)
    }

    #[request]
    fn start_batch(&mut self, request: StartBatch, turn: &mut Turn<'_, Self>) -> Result<Later<BatchResult>, Fault> {
        let (held, later) = turn.hold();
        let serial = self.take_serial();
        self.batches.insert(serial, held);
        turn.to(turn.parent()).ask(&ControlStartBatch(request.0), &ForwardBatch { serial })?;

        Ok(later)
    }

    #[request]
    fn stop_daemon(&mut self, request: StopDaemon, turn: &mut Turn<'_, Self>) -> Result<Later<StopResult>, Fault> {
        let (held, later) = turn.hold();
        let serial = self.take_serial();
        self.stops.insert(serial, held);
        turn.to(turn.parent()).ask(&ControlStop(request), &ForwardStop { serial })?;

        Ok(later)
    }

    #[request]
    fn restart_daemon(
        &mut self,
        request: RestartDaemon,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Later<RestartResult>, Fault> {
        let (held, later) = turn.hold();
        let serial = self.take_serial();
        self.restarts.insert(serial, held);
        turn.to(turn.parent()).ask(&ControlRestart(request), &ForwardRestart { serial })?;

        Ok(later)
    }

    #[request]
    fn configure_daemon(
        &mut self,
        request: ConfigureDaemon,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Later<DaemonConfigured>, Fault> {
        let (held, later) = turn.hold();
        let serial = self.take_serial();
        self.configures.insert(serial, held);
        turn.to(turn.parent()).ask(&ControlConfigure(request), &ForwardConfigure { serial })?;

        Ok(later)
    }

    #[request]
    fn sync_publish(&mut self, request: SyncPublish, turn: &mut Turn<'_, Self>) -> Result<Later<PublishSynced>, Fault> {
        let (held, later) = turn.hold();
        let serial = self.take_serial();
        self.syncs.insert(serial, held);
        turn.to(turn.parent()).ask(&ControlSyncPublish(request), &ForwardSyncPublish { serial })?;

        Ok(later)
    }

    #[answer]
    fn start_answered(
        &mut self,
        (answered, ForwardStart { serial }): (Answered<StartResult>, ForwardStart),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(held) = self.starts.remove(&serial) else {
            return Ok(());
        };
        let reply = match answered {
            Answered::Yes(result) => result,
            Answered::No(why) => {
                StartResult::Refused(StartRefused::SpawnRefused(text!("daemons root unavailable: {why:?}")))
            }
        };
        turn.answer(held, &reply)?;

        Ok(())
    }

    #[answer]
    fn batch_answered(
        &mut self,
        (answered, ForwardBatch { serial }): (Answered<BatchResult>, ForwardBatch),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(held) = self.batches.remove(&serial) else {
            return Ok(());
        };
        let reply = match answered {
            Answered::Yes(result) => result,
            Answered::No(why) => BatchResult::Refused(crate::BatchRefused::SpecRefused {
                daemon: crate::DaemonId::singleton(Daemons::NAME),
                reason: StartRefused::SpawnRefused(text!("daemons root unavailable: {why:?}")),
            }),
        };
        turn.answer(held, &reply)?;

        Ok(())
    }

    #[answer]
    fn stop_answered(
        &mut self,
        (answered, ForwardStop { serial }): (Answered<StopResult>, ForwardStop),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(held) = self.stops.remove(&serial) else {
            return Ok(());
        };
        let reply = match answered {
            Answered::Yes(result) => result,
            Answered::No(_) => StopResult::Refused(StopRefused::NotRunning(crate::DaemonId::singleton(Daemons::NAME))),
        };
        turn.answer(held, &reply)?;

        Ok(())
    }

    #[answer]
    fn restart_answered(
        &mut self,
        (answered, ForwardRestart { serial }): (Answered<RestartResult>, ForwardRestart),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(held) = self.restarts.remove(&serial) else {
            return Ok(());
        };
        let reply = match answered {
            Answered::Yes(result) => result,
            Answered::No(why) => RestartResult::Refused(RestartRefused::RespawnFailed(StartRefused::SpawnRefused(
                text!("daemons root unavailable: {why:?}"),
            ))),
        };
        turn.answer(held, &reply)?;

        Ok(())
    }

    #[answer]
    fn configure_answered(
        &mut self,
        (answered, ForwardConfigure { serial }): (Answered<DaemonConfigured>, ForwardConfigure),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(held) = self.configures.remove(&serial) else {
            return Ok(());
        };
        if let Answered::Yes(result) = answered {
            turn.answer(held, &result)?;
        }

        Ok(())
    }

    #[answer]
    fn sync_publish_answered(
        &mut self,
        (answered, ForwardSyncPublish { serial }): (Answered<PublishSynced>, ForwardSyncPublish),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(held) = self.syncs.remove(&serial) else {
            return Ok(());
        };
        let reply = match answered {
            Answered::Yes(result) => result,
            Answered::No(why) => {
                PublishSynced::Failed { kind: Daemons::NAME, why: text!("daemons root unavailable: {why:?}") }
            }
        };
        turn.answer(held, &reply)?;

        Ok(())
    }

    const fn take_serial(&mut self) -> u64 {
        let serial = self.next;
        self.next += 1;
        serial
    }
}
