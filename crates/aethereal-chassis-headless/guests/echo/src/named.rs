//! Real WASM guest actors verifying `spawn_named*` (protocol-level `spawns(P)`, `Origin::Head`, `Origin::Locked`,
//! `spawn_named_raw`) and `turn.terminate_child` with cascading teardown and ADR-0076 respawn parity.

use crate::{Ping, Pong, Shut};
use aethereal_actor::{
    ActorRef, Anywhere, Beginning, Bytes, ErasedActorRef, Fault, Origin, Portability, ProtocolRef, Refused, Top, Turn,
    actor, protocol,
};
use aethereal_data::{Bound, KindName, PathSegment, Plain};

/// Empty startup config for `NamedBoss`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.guest.named_empty")]
pub struct NamedEmpty;

/// Startup config for `NamedLeaf`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.guest.named_leaf_config")]
pub struct NamedLeafConfig {
    pub tag: u64,
}

/// Reply from `NamedLeaf` proving its generation, tag, and live grandchild reference.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Bound)]
#[kind(name = "aether.guest.named_reply")]
pub struct NamedReply {
    pub generation: u64,
    pub tag: u64,
    pub sub: ActorRef<NamedSub>,
}

/// Protocol declared in `NamedBoss`'s `spawns(NamedWorker)` for dynamic `spawn_named*`.
#[protocol(Ping(answers = NamedReply))]
pub struct NamedWorker;

/// Asks `NamedBoss` to spawn a published (`Origin::Head`) child by `kind` and `key` under `NamedWorker`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.guest.spawn_named_head")]
pub struct SpawnNamedHead {
    pub kind: KindName,
    pub key: u64,
    pub tag: u64,
}

/// Asks `NamedBoss` to spawn a locked (`Origin::Locked`) child by `kind` and `key` under `NamedWorker`.
#[derive(Bound)]
#[kind(name = "aether.guest.spawn_named_locked")]
pub struct SpawnNamedLocked {
    pub blob: Bytes,
    pub kind: KindName,
    pub key: u64,
    pub tag: u64,
}

/// Raw config input for `SpawnNamedRawHead`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.guest.raw_config_kind")]
pub enum RawConfigKind {
    Valid { tag: u64 },
    Invalid,
}

/// Asks `NamedBoss` to spawn a published (`Origin::Head`) child with raw config bytes under `NamedWorker`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.guest.spawn_named_raw_head")]
pub struct SpawnNamedRawHead {
    pub kind: KindName,
    pub key: u64,
    pub input: RawConfigKind,
}

/// Typed outcome of a `NamedBoss` dynamic spawn attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Bound)]
#[kind(name = "aether.guest.named_outcome")]
pub enum NamedOutcome {
    Spawned { child: ErasedActorRef },
    KeyTaken,
    Nonconforming,
    Unplaced,
    NoHead,
    NotMade,
    Config,
    Other,
}

/// Asks `NamedBoss` to invoke `turn.terminate_child(target)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Bound)]
#[kind(name = "aether.guest.terminate_target")]
pub struct TerminateTarget {
    pub target: ErasedActorRef,
}

/// Result of `turn.terminate_child`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.guest.terminate_outcome")]
pub struct TerminateOutcome {
    pub accepted: bool,
}

/// Asks `NamedBoss` to resolve a logical child path (`<boss>/<kind>:<key>`) via `turn.resolve`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.guest.resolve_logical")]
pub struct ResolveLogical {
    pub kind: KindName,
    pub key: u64,
}

/// Outcome of resolving a logical child path from inside WASM.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Bound)]
#[kind(name = "aether.guest.resolved_target")]
pub enum ResolvedTarget {
    Found { actor: ErasedActorRef },
    Missing,
}

/// Grandchild spawned beneath each `NamedLeaf` to prove cascading teardown on `terminate_child`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain, Portability)]
#[kind(name = "aether.guest.named_sub")]
pub struct NamedSub {
    pub tag: u64,
}

#[actor(parent = NamedLeaf)]
impl NamedSub {
    fn begin(config: Self) -> Result<Self, Fault> {
        Ok(config)
    }

    #[request]
    fn ping(&mut self, _: Ping) -> Result<Pong, Fault> {
        Ok(Pong { n: self.tag })
    }
}

/// Keyed replaceable child conforming to `NamedWorker`, spawning a `NamedSub` grandchild in `begin`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Bound, Portability)]
#[kind(name = "aether.guest.named_leaf")]
pub struct NamedLeaf {
    pub tag: u64,
    pub generation: u64,
    pub sub: ActorRef<NamedSub>,
}

#[actor(parent = Anywhere, key = u64, replaceable, spawns(NamedSub))]
impl NamedLeaf {
    fn begin(config: NamedLeafConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let Some(generation) = turn.generation() else {
            return Err(Fault::bare::<NamedEmpty>());
        };
        let Ok(sub) = turn.spawn::<NamedSub>(&(), NamedSub { tag: config.tag }) else {
            return Err(Fault::bare::<NamedEmpty>());
        };

        Ok(Self { tag: config.tag, generation, sub })
    }

    #[request]
    fn ping(&mut self, _: Ping) -> Result<NamedReply, Fault> {
        Ok(NamedReply { generation: self.generation, tag: self.tag, sub: self.sub })
    }

    #[tell]
    fn shut(&mut self, _: Shut, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.close();

        Ok(())
    }
}

/// Keyed replaceable child that does NOT conform to `NamedWorker` (for testing `Refused::Nonconforming`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain, Portability)]
#[kind(name = "aether.guest.wrong_leaf")]
pub struct WrongLeaf;

#[actor(parent = Anywhere, key = u64, replaceable)]
impl WrongLeaf {
    fn begin(_: NamedLeafConfig) -> Result<Self, Fault> {
        Ok(Self)
    }

    #[tell]
    fn shut(&mut self, _: Shut, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.close();

        Ok(())
    }
}

/// Keyed replaceable child conforming to `NamedWorker` but restricted to `parent = NamedSub` (`Refused::Unplaced`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain, Portability)]
#[kind(name = "aether.guest.restricted_leaf")]
pub struct RestrictedLeaf {
    pub tag: u64,
}

#[actor(parent = NamedSub, key = u64, replaceable)]
impl RestrictedLeaf {
    fn begin(config: NamedLeafConfig) -> Result<Self, Fault> {
        Ok(Self { tag: config.tag })
    }

    #[request]
    fn ping(&mut self, _: Ping, turn: &mut Turn<'_, Self>) -> Result<NamedReply, Fault> {
        Ok(NamedReply { generation: 0, tag: self.tag, sub: turn.parent() })
    }
}

/// WASM supervisor declaring ONLY protocol-level `spawns(NamedWorker)` (no concrete child actor types).
#[derive(Plain, Portability)]
#[kind(name = "aether.guest.named_boss")]
pub struct NamedBoss;

#[actor(parent = Top, spawns(NamedWorker))]
impl NamedBoss {
    fn begin(_: NamedEmpty) -> Result<Self, Fault> {
        Ok(Self)
    }

    #[request]
    fn spawn_head(&mut self, msg: SpawnNamedHead, turn: &mut Turn<'_, Self>) -> Result<NamedOutcome, Fault> {
        let config = NamedLeafConfig { tag: msg.tag };
        let result = turn.spawn_named::<NamedWorker>(&msg.kind, &msg.key, &config);

        Ok(classify_named(result))
    }

    #[request]
    fn spawn_locked(&mut self, msg: SpawnNamedLocked, turn: &mut Turn<'_, Self>) -> Result<NamedOutcome, Fault> {
        let config = NamedLeafConfig { tag: msg.tag };
        let result = turn.spawn_named_from::<NamedWorker>(Origin::Locked(&msg.blob), &msg.kind, &msg.key, &config);

        Ok(classify_named(result))
    }

    #[request]
    fn spawn_raw(&mut self, msg: SpawnNamedRawHead, turn: &mut Turn<'_, Self>) -> Result<NamedOutcome, Fault> {
        let segment = PathSegment::new(msg.kind.clone(), &msg.key);
        let bytes = match msg.input {
            RawConfigKind::Valid { tag } => aethereal_data::to_bytes(&NamedLeafConfig { tag }).unwrap_or_default(),
            RawConfigKind::Invalid => vec![0xff, 0xff],
        };
        let result = turn.spawn_named_raw::<NamedWorker>(&msg.kind, segment.key(), &bytes);

        Ok(classify_named(result))
    }

    #[request]
    fn terminate(&mut self, msg: TerminateTarget, turn: &mut Turn<'_, Self>) -> Result<TerminateOutcome, Fault> {
        let accepted = turn.terminate_child(msg.target);

        Ok(TerminateOutcome { accepted })
    }

    #[request]
    fn resolve_logical(&mut self, msg: ResolveLogical, turn: &mut Turn<'_, Self>) -> Result<ResolvedTarget, Fault> {
        let segment = PathSegment::new(msg.kind, &msg.key);
        let Ok(logical) = turn.path().child(&segment) else {
            return Ok(ResolvedTarget::Missing);
        };
        let outcome = match turn.resolve(&logical) {
            Some(actor) => ResolvedTarget::Found { actor },
            None => ResolvedTarget::Missing,
        };

        Ok(outcome)
    }
}

/// Maps a dynamic `spawn_named*` result into its typed [`NamedOutcome`].
fn classify_named(result: Result<ProtocolRef<NamedWorker>, Refused>) -> NamedOutcome {
    match result {
        Ok(child) => NamedOutcome::Spawned { child: child.into() },
        Err(Refused::KeyTaken) => NamedOutcome::KeyTaken,
        Err(Refused::Nonconforming) => NamedOutcome::Nonconforming,
        Err(Refused::Unplaced) => NamedOutcome::Unplaced,
        Err(Refused::NoHead) => NamedOutcome::NoHead,
        Err(Refused::NotMade) => NamedOutcome::NotMade,
        Err(Refused::Config) => NamedOutcome::Config,
        Err(_) => NamedOutcome::Other,
    }
}
