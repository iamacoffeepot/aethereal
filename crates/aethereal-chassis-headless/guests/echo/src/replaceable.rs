//! Real WASM replaceable guest actors used to verify end-to-end WASM guest parity (ADR-0076).

use crate::{Crash, Ping, Pong, Shut};
use aethereal_actor::{
    ActorRef, Answered, Beginning, Bytes, Fault, Held, Later, Origin, Portability, Refused, Top, Turn, Unanswered,
    actor, path,
};
use aethereal_data::{Bound, Plain};

/// Empty config for WASM replaceable test actors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.guest.phoenix_empty")]
pub struct PhoenixEmpty;

/// Asks `PhoenixHost` to spawn `Phoenix` with `tag`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.guest.spawn_phoenix")]
pub struct SpawnPhoenix {
    pub tag: u64,
}

/// Asks `PhoenixHost` to spawn `Phoenix` from a WASM blob with `tag`.
#[derive(Bound)]
#[kind(name = "aether.guest.spawn_phoenix_from")]
pub struct SpawnPhoenixFrom {
    pub blob: Bytes,
    pub tag: u64,
}

/// Outcome of `PhoenixHost` spawning `Phoenix`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.guest.phoenix_spawned")]
pub enum PhoenixSpawned {
    Spawned { id_bits: u64 },
    KeyTaken,
    Other,
}

/// Reply from `Phoenix` containing its monotonic generation and tag.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.guest.phoenix_reply")]
pub struct PhoenixReply {
    pub generation: u64,
    pub tag: u64,
}

/// Asks `PhoenixClient` to query `Phoenix` via `path::<Phoenix>(())`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.guest.probe_phoenix")]
pub struct ProbePhoenix;

/// Outcome of `PhoenixClient` probing `Phoenix`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.guest.phoenix_status")]
pub enum PhoenixStatus {
    Live { generation: u64, tag: u64 },
    Ended,
    Missing,
}

/// Asks `PhoenixClient` to snapshot the live `ActorRef<Phoenix>` via `turn.found(&path::<Phoenix>(()))`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.guest.capture_phoenix")]
pub struct CapturePhoenix;

/// Asks `PhoenixClient` to ping the previously captured `ActorRef<Phoenix>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.guest.probe_captured")]
pub struct ProbeCaptured;

/// Context for `PhoenixClient`'s pending ask.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.guest.phoenix_ctx")]
pub struct PhoenixCtx;

/// A replaceable WASM guest actor beneath `PhoenixHost`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain, Portability)]
#[kind(name = "aether.guest.phoenix")]
pub struct Phoenix {
    pub tag: u64,
    pub begin_gen: u64,
}

#[actor(parent = PhoenixHost, replaceable)]
impl Phoenix {
    fn begin(config: Self, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let generation = turn.generation().expect("replaceable WASM guest has a generation in begin");

        Ok(Self { tag: config.tag, begin_gen: generation })
    }

    #[request]
    fn ping(&mut self, _: Ping, turn: &mut Turn<'_, Self>) -> Result<PhoenixReply, Fault> {
        let generation = turn.generation().expect("replaceable WASM guest has a generation in turn");
        assert_eq!(generation, self.begin_gen);

        Ok(PhoenixReply { generation, tag: self.tag })
    }

    #[tell]
    fn shut(&mut self, _: Shut, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.close();

        Ok(())
    }

    #[tell]
    fn crash(&mut self, _: Crash) -> Result<(), Fault> {
        panic!("intentional WASM trap in replaceable guest");
    }
}

/// A WASM guest root supervising replaceable child `Phoenix`.
#[derive(Plain, Portability)]
#[kind(name = "aether.guest.phoenix_host")]
pub struct PhoenixHost;

#[actor(parent = Top, spawns(Phoenix))]
impl PhoenixHost {
    fn begin(_: PhoenixEmpty) -> Result<Self, Fault> {
        Ok(Self)
    }

    #[request]
    fn spawn_phoenix(&mut self, msg: SpawnPhoenix, turn: &mut Turn<'_, Self>) -> Result<PhoenixSpawned, Fault> {
        let outcome = match turn.spawn::<Phoenix>(&(), Phoenix { tag: msg.tag, begin_gen: 0 }) {
            Ok(actor_ref) => PhoenixSpawned::Spawned { id_bits: actor_ref.seated().id.bits() },
            Err(Refused::KeyTaken) => PhoenixSpawned::KeyTaken,
            Err(_) => PhoenixSpawned::Other,
        };

        Ok(outcome)
    }

    #[request]
    fn spawn_phoenix_from(
        &mut self,
        msg: SpawnPhoenixFrom,
        turn: &mut Turn<'_, Self>,
    ) -> Result<PhoenixSpawned, Fault> {
        let outcome =
            match turn.spawn_from::<Phoenix>(Origin::Blob(&msg.blob), &(), &Phoenix { tag: msg.tag, begin_gen: 0 }) {
                Ok(actor_ref) => PhoenixSpawned::Spawned { id_bits: actor_ref.seated().id.bits() },
                Err(Refused::KeyTaken) => PhoenixSpawned::KeyTaken,
                Err(_) => PhoenixSpawned::Other,
            };

        Ok(outcome)
    }

    #[request]
    fn has_phoenix(&mut self, _: Ping, turn: &mut Turn<'_, Self>) -> Result<Pong, Fault> {
        let present = u64::from(turn.child::<Phoenix>(turn.me(), &()).is_some());

        Ok(Pong { n: present })
    }
}

/// A WASM guest root addressing `Phoenix` through `path::<Phoenix>(())` and `turn.found`.
#[derive(Bound, Portability)]
#[kind(name = "aether.guest.phoenix_client")]
pub struct PhoenixClient {
    captured: Option<ActorRef<Phoenix>>,
    pending: Option<Held<PhoenixStatus>>,
}

#[actor(parent = Top, depends(PhoenixHost))]
impl PhoenixClient {
    fn begin(_: PhoenixEmpty) -> Result<Self, Fault> {
        Ok(Self { captured: None, pending: None })
    }

    #[request]
    fn capture(&mut self, _: CapturePhoenix, turn: &mut Turn<'_, Self>) -> Result<Pong, Fault> {
        self.captured = turn.found(&path::<Phoenix>(()));
        let bits = self.captured.map_or(0, |actor_ref| actor_ref.seated().id.bits());

        Ok(Pong { n: bits })
    }

    #[request]
    fn probe(&mut self, _: ProbePhoenix, turn: &mut Turn<'_, Self>) -> Result<Later<PhoenixStatus>, Fault> {
        let (held, later) = turn.hold::<PhoenixStatus>();
        self.pending = Some(held);
        turn.to(path::<Phoenix>(())).ask(&Ping { n: 0 }, &PhoenixCtx)?;

        Ok(later)
    }

    #[request]
    fn probe_captured(&mut self, _: ProbeCaptured, turn: &mut Turn<'_, Self>) -> Result<Later<PhoenixStatus>, Fault> {
        let (held, later) = turn.hold::<PhoenixStatus>();
        let Some(captured) = self.captured else {
            turn.answer(held, &PhoenixStatus::Missing)?;
            return Ok(later);
        };
        self.pending = Some(held);
        turn.to(captured).ask(&Ping { n: 0 }, &PhoenixCtx)?;

        Ok(later)
    }

    #[answer]
    fn on_reply(
        &mut self,
        (answer, _): (Answered<PhoenixReply>, PhoenixCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if let Some(held) = self.pending.take() {
            let status = match answer {
                Answered::Yes(reply) => PhoenixStatus::Live { generation: reply.generation, tag: reply.tag },
                Answered::No(Unanswered::Ended) => PhoenixStatus::Ended,
                Answered::No(_) => PhoenixStatus::Missing,
            };
            turn.answer(held, &status)?;
        }

        Ok(())
    }
}
