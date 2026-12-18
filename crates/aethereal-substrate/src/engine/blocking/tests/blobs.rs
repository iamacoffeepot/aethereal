//! Blobs pinned in a blocking actor's own state across turns, from `begin`, arriving mail, `turn.put`, and ask
//! contexts (ADR-0014, ADR-0072).

use super::ENGINES;
use crate::Engine;
use crate::harness::{Bench, Harness, Steps, Unheard};
use aethereal_actor::{ActorRef, Answered, Beginning, BlockingTurn, Bytes, Fault, Later, Turn, Utf8, actor};
use aethereal_data::{Bound, Digest, KindId, Plain};
use std::num::NonZeroUsize;

/// Deterministic payload bytes built from `(byte, len)` so messages cross `Actors` without raw `Vec<u8>`.
fn pattern(byte: u8, len: u16) -> Vec<u8> {
    vec![byte; usize::from(len)]
}

/// Fault returned when a test blob `turn.put` is refused.
#[derive(Plain)]
#[kind(name = "aether.test.blocking.put_refused")]
struct PutRefused;

/// Configuration for a [`Keeper`]: optional blob handed in at birth and optional pattern to `turn.put` in `begin`.
#[derive(Bound)]
#[kind(name = "aether.test.blocking.keeper_config")]
struct KeeperConfig {
    from_config: Option<Bytes>,
    put_in_begin: Option<(u8, u16)>,
    peer: ActorRef<EchoPeer>,
}

/// Asks a [`Keeper`] to store a `Bytes` and a `Utf8` from mail in its state.
#[derive(Bound)]
#[kind(name = "aether.test.blocking.stash_blobs")]
struct StashBlobs {
    bytes: Bytes,
    text: Utf8,
}

/// Asks a [`Keeper`] to `turn.put` bytes, optionally hash them, and retain the blob in its state.
#[derive(Plain)]
#[kind(name = "aether.test.blocking.put_and_keep")]
struct PutAndKeep {
    byte: u8,
    len: u16,
    hash_now: bool,
}

/// Asks a [`Keeper`] to read every blob currently held in its state, without carrying any blobs in this message.
#[derive(Plain)]
#[kind(name = "aether.test.blocking.read_held")]
struct ReadHeld;

/// Digests of every blob [`Keeper`] read out of its own state.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.blocking.held_contents")]
struct HeldContents {
    from_config: Option<Digest>,
    from_begin_put: Option<Digest>,
    stashed_bytes: Option<Digest>,
    stashed_shared: Option<Digest>,
    stashed_hash: Option<Digest>,
    stashed_text: Option<Digest>,
    put_bytes: Option<Digest>,
    put_hash: Option<Digest>,
}

/// Asks a [`Keeper`] to forward a blob, put-and-send an unkept blob, and ask its peer with a blob in the ask context.
#[derive(Bound)]
#[kind(name = "aether.test.blocking.forward_and_ask")]
struct ForwardAndAsk {
    incoming: Bytes,
    ephemeral_byte: u8,
    ephemeral_len: u16,
    drop_after_ask: bool,
}

/// Asks a [`Keeper`] to drop every blob it holds.
#[derive(Plain)]
#[kind(name = "aether.test.blocking.clear_held")]
struct ClearHeld;

/// Asks a [`Keeper`] to panic while holding blobs.
#[derive(Plain)]
#[kind(name = "aether.test.blocking.panic_now")]
struct PanicNow;

/// Request answered via `turn.hold()` + `turn.answer(held)` inside the same blocking turn.
#[derive(Plain)]
#[kind(name = "aether.test.blocking.hold_and_answer_now")]
struct HoldAndAnswerNow;

/// Empty acknowledgement.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.blocking.ack")]
struct Ack;

/// Forwarded blobs sent to [`EchoPeer`].
#[derive(Bound)]
#[kind(name = "aether.test.blocking.forwarded")]
struct Forwarded {
    kept: Bytes,
    ephemeral: Bytes,
}

/// Request sent to [`EchoPeer`], which echoes no blobs back so only the ask context pins the blob.
#[derive(Plain)]
#[kind(name = "aether.test.blocking.ping_peer")]
struct PingPeer;

/// Answer from [`EchoPeer`].
#[derive(Plain)]
#[kind(name = "aether.test.blocking.pong_peer")]
struct PongPeer;

/// Ask context kept by [`Keeper`] across a request to [`EchoPeer`].
#[derive(Bound)]
#[kind(name = "aether.test.blocking.ask_blob_ctx")]
struct AskBlobCtx {
    ctx_blob: Bytes,
}

/// A sync peer that records forwarded blob digests and answers pings.
#[derive(Plain)]
#[kind(name = "aether.test.blocking.echo_peer")]
struct EchoPeer {
    forwarded_kept: Vec<Digest>,
    forwarded_ephemeral: Vec<Digest>,
}

#[actor]
impl EchoPeer {
    fn begin(_: Ack) -> Result<Self, Fault> {
        Ok(Self { forwarded_kept: Vec::new(), forwarded_ephemeral: Vec::new() })
    }

    #[tell]
    fn forwarded(&mut self, msg: Forwarded, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.forwarded_kept.push(Digest::of(turn.read(&msg.kept)));
        self.forwarded_ephemeral.push(Digest::of(turn.read(&msg.ephemeral)));

        Ok(())
    }

    #[request]
    fn ping(&mut self, _: PingPeer) -> Result<PongPeer, Fault> {
        Ok(PongPeer)
    }
}

/// A blocking actor that keeps blobs in its state across turns from birth, mail, and `turn.put`.
#[derive(Bound)]
#[kind(name = "aether.test.blocking.keeper")]
struct Keeper {
    peer: ActorRef<EchoPeer>,
    from_config: Option<Bytes>,
    from_begin_put: Option<Bytes>,
    stashed_bytes: Option<Bytes>,
    stashed_text: Option<Utf8>,
    put_blob: Option<Bytes>,
    answer_ctx_read: Option<Digest>,
}

#[actor(blocking)]
impl Keeper {
    fn begin(config: KeeperConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let from_begin_put = match config.put_in_begin {
            Some((byte, len)) => Some(
                turn.put(pattern(byte, len)).map_err(|_| Fault::of_parts(KindId::of::<PutRefused>(), Vec::new()))?,
            ),
            None => None,
        };

        Ok(Self {
            peer: config.peer,
            from_config: config.from_config,
            from_begin_put,
            stashed_bytes: None,
            stashed_text: None,
            put_blob: None,
            answer_ctx_read: None,
        })
    }

    #[request]
    fn stash(&mut self, msg: StashBlobs) -> Result<Ack, Fault> {
        self.stashed_bytes = Some(msg.bytes);
        self.stashed_text = Some(msg.text);

        Ok(Ack)
    }

    #[request]
    fn put_and_keep(&mut self, msg: PutAndKeep, turn: &mut BlockingTurn<'_, Self>) -> Result<Ack, Fault> {
        let blob = turn
            .put(pattern(msg.byte, msg.len))
            .map_err(|_| Fault::of_parts(KindId::of::<PutRefused>(), Vec::new()))?;
        if msg.hash_now {
            let _ = turn.hash(&blob);
        }
        self.put_blob = Some(blob);

        Ok(Ack)
    }

    #[request]
    fn read_held(&mut self, _: ReadHeld, turn: &mut BlockingTurn<'_, Self>) -> Result<HeldContents, Fault> {
        let stashed_shared = self
            .stashed_bytes
            .as_ref()
            .and_then(|blob| turn.read_shared(blob))
            .map(|shared| Digest::of(shared.bytes()));
        let stashed_hash = self.stashed_bytes.as_ref().map(|blob| turn.hash(blob));
        let put_hash = self.put_blob.as_ref().map(|blob| turn.hash(blob));

        Ok(HeldContents {
            from_config: self.from_config.as_ref().map(|blob| Digest::of(turn.read(blob))),
            from_begin_put: self.from_begin_put.as_ref().map(|blob| Digest::of(turn.read(blob))),
            stashed_bytes: self.stashed_bytes.as_ref().map(|blob| Digest::of(turn.read(blob))),
            stashed_shared,
            stashed_hash,
            stashed_text: self.stashed_text.as_ref().map(|text| Digest::of(turn.read_utf8(text).as_bytes())),
            put_bytes: self.put_blob.as_ref().map(|blob| Digest::of(turn.read(blob))),
            put_hash,
        })
    }

    #[request]
    fn forward_and_ask(&mut self, msg: ForwardAndAsk, turn: &mut BlockingTurn<'_, Self>) -> Result<Ack, Fault> {
        let ephemeral = turn
            .put(pattern(msg.ephemeral_byte, msg.ephemeral_len))
            .map_err(|_| Fault::of_parts(KindId::of::<PutRefused>(), Vec::new()))?;
        let ctx_blob = msg.incoming.clone();
        turn.to(self.peer).send(&Forwarded { kept: msg.incoming.clone(), ephemeral })?;
        turn.to(self.peer).ask(&PingPeer, &AskBlobCtx { ctx_blob })?;
        if !msg.drop_after_ask {
            self.stashed_bytes = Some(msg.incoming);
        }

        Ok(Ack)
    }

    #[answer]
    fn pong(
        &mut self,
        (answered, ctx): (Answered<PongPeer>, AskBlobCtx),
        turn: &mut BlockingTurn<'_, Self>,
    ) -> Result<(), Fault> {
        if matches!(answered, Answered::Yes(_)) {
            self.answer_ctx_read = Some(Digest::of(turn.read(&ctx.ctx_blob)));
        }

        Ok(())
    }

    #[request]
    fn clear(&mut self, _: ClearHeld) -> Result<Ack, Fault> {
        self.from_config = None;
        self.from_begin_put = None;
        self.stashed_bytes = None;
        self.stashed_text = None;
        self.put_blob = None;

        Ok(Ack)
    }

    #[request]
    fn hold_and_answer_now(
        &mut self,
        _: HoldAndAnswerNow,
        turn: &mut BlockingTurn<'_, Self>,
    ) -> Result<Later<Ack>, Fault> {
        let (held, later) = turn.hold();
        turn.answer(held, &Ack)?;

        Ok(later)
    }

    #[request]
    fn panic_now(&mut self, _: PanicNow) -> Result<Ack, Fault> {
        panic!("intentional panic while holding blobs");
    }
}

type Setup = (Harness<Bench>, ActorRef<EchoPeer>, ActorRef<Keeper>);

fn setup(
    (parts, hops): (usize, usize),
    config_bytes: Option<&[u8]>,
    put_in_begin: Option<(u8, u16)>,
) -> Result<Setup, Unheard> {
    let Some(parts) = NonZeroUsize::new(parts) else {
        panic!("no engine has no parts");
    };
    let mut harness = Harness::bare(Engine::new(parts, 1024, 1 << 20, 1 << 20, hops).ready())?;
    harness.add_root::<EchoPeer>(&(), Ack)?;
    harness.settle();
    let peer = harness.root::<EchoPeer>();
    let from_config = match config_bytes {
        Some(bytes) => Some(harness.put(bytes.to_vec())?),
        None => None,
    };
    harness.add_root::<Keeper>(&(), KeeperConfig { from_config, put_in_begin, peer })?;
    harness.settle();
    let keeper = harness.root::<Keeper>();

    Ok((harness, peer, keeper))
}

#[test]
fn a_blocking_actor_reads_bytes_and_utf8_held_in_state_across_turns_and_reclaims_them_on_drop() -> Result<(), Unheard> {
    // Catches held Bytes/Utf8 omitted from subsequent snapshots, swept prematurely while only actor state pins them,
    // or leaked after the blocking actor drops them.
    let config_raw = b"from config";
    let begin_put_raw = pattern(0x42, 37);
    let raw = b"held bytes across turns";
    let text = "gr\u{00fc}\u{00df}e across turns";

    for engine in ENGINES {
        let (mut harness, _, keeper) = setup(engine, Some(config_raw), Some((0x42, 37)))?;
        let bytes_blob = harness.put(raw.to_vec())?;
        let text_blob = harness.put_utf8(text.to_owned())?;

        let stashed = harness.ask(keeper, &StashBlobs { bytes: bytes_blob, text: text_blob })?;
        harness.settle_blocking();
        assert_eq!(harness.answer(stashed)?, Answered::Yes(Ack), "{engine:?}: stash answered");

        // Advance steps with no mail carrying any blobs so sweeps run while only Keeper's state holds them.
        harness.settle();
        let read = harness.ask(keeper, &ReadHeld)?;
        harness.settle_blocking();
        let Answered::Yes(contents) = harness.answer(read)? else {
            panic!("{engine:?}: ReadHeld must be answered");
        };

        assert_eq!(contents.from_config, Some(Digest::of(config_raw)), "{engine:?}: config blob readable");
        assert_eq!(
            contents.from_begin_put,
            Some(Digest::of(&begin_put_raw)),
            "{engine:?}: begin turn.put blob readable"
        );
        assert_eq!(contents.stashed_bytes, Some(Digest::of(raw)), "{engine:?}: stashed Bytes readable");
        assert_eq!(contents.stashed_shared, Some(Digest::of(raw)), "{engine:?}: read_shared on held Bytes");
        assert_eq!(contents.stashed_hash, Some(Digest::of(raw)), "{engine:?}: hash on held Bytes");
        assert_eq!(contents.stashed_text, Some(Digest::of(text.as_bytes())), "{engine:?}: stashed Utf8 readable");

        let cleared = harness.ask(keeper, &ClearHeld)?;
        harness.settle_blocking();
        assert_eq!(harness.answer(cleared)?, Answered::Yes(Ack), "{engine:?}: clear answered");
        harness.settle();

        assert_eq!(
            harness.host().engine().blobs_held(),
            (0, 0),
            "{engine:?}: every held blob is swept once dropped from blocking state"
        );
    }

    Ok(())
}

#[test]
fn a_blocking_turn_that_puts_and_keeps_a_blob_exposes_it_to_an_already_queued_next_turn() -> Result<(), Unheard> {
    // Catches a queued turn dispatched in the same landing step missing a blob that Turn 1 just put (before step fold
    // inserts it into Blobs), and ensures the pending Arc handle is released once the store holds and later sweeps it.
    let payload = pattern(0x7a, 91);

    for engine in ENGINES {
        let (mut harness, _, keeper) = setup(engine, None, None)?;

        // Queue Turn 1 and Turn 2 before pumping so Turn 2 sits in Relay::inbox when Turn 1 lands.
        let put_ask = harness.ask(keeper, &PutAndKeep { byte: 0x7a, len: 91, hash_now: true })?;
        harness.settle();
        let read_queued = harness.ask(keeper, &ReadHeld)?;
        harness.settle();
        harness.settle_blocking();

        assert_eq!(harness.answer(put_ask)?, Answered::Yes(Ack), "{engine:?}: put answered");
        let Answered::Yes(contents) = harness.answer(read_queued)? else {
            panic!("{engine:?}: queued ReadHeld must be answered");
        };
        assert_eq!(contents.put_bytes, Some(Digest::of(&payload)), "{engine:?}: queued Turn 2 read Turn 1's put");
        assert_eq!(contents.put_hash, Some(Digest::of(&payload)), "{engine:?}: queued Turn 2 read Turn 1's hash");

        // A later turn in a subsequent step reads from Blobs (clearing pending handle), then ClearHeld sweeps cleanly.
        let read_later = harness.ask(keeper, &ReadHeld)?;
        harness.settle_blocking();
        let Answered::Yes(later) = harness.answer(read_later)? else {
            panic!("{engine:?}: later ReadHeld must be answered");
        };
        assert_eq!(later.put_bytes, Some(Digest::of(&payload)), "{engine:?}: later Turn 3 still reads blob");

        let cleared = harness.ask(keeper, &ClearHeld)?;
        harness.settle_blocking();
        assert_eq!(harness.answer(cleared)?, Answered::Yes(Ack));
        harness.settle();
        assert_eq!(harness.host().engine().blobs_held(), (0, 0), "{engine:?}: put blob is reclaimed with zero leaks");
    }

    Ok(())
}

#[test]
fn forwarding_and_ask_context_blobs_stay_readable_and_do_not_leak_pins() -> Result<(), Unheard> {
    // Catches state-pin delta drift when blobs are forwarded in outgoing mail, put-and-sent without being kept, or
    // carried only inside an ask's Written context (so only Item::Answer::asking.context pins them when the reply lands).
    let kept_data = b"carried in ask context and forwarded";
    let ephemeral_data = pattern(0x33, 44);

    for engine in ENGINES {
        for drop_after_ask in [false, true] {
            let (mut harness, peer, keeper) = setup(engine, None, None)?;
            let incoming = harness.put(kept_data.to_vec())?;

            let asked = harness
                .ask(keeper, &ForwardAndAsk { incoming, ephemeral_byte: 0x33, ephemeral_len: 44, drop_after_ask })?;
            harness.settle_blocking();
            assert_eq!(harness.answer(asked)?, Answered::Yes(Ack), "{engine:?} drop={drop_after_ask}: answered");

            assert_eq!(
                harness.state(peer)?.forwarded_kept,
                vec![Digest::of(kept_data)],
                "{engine:?} drop={drop_after_ask}: peer read forwarded blob"
            );
            assert_eq!(
                harness.state(peer)?.forwarded_ephemeral,
                vec![Digest::of(&ephemeral_data)],
                "{engine:?} drop={drop_after_ask}: peer read ephemeral put blob"
            );
            assert_eq!(
                harness.state(keeper)?.answer_ctx_read,
                Some(Digest::of(kept_data)),
                "{engine:?} drop={drop_after_ask}: blocking answer handler read blob pinned by ask context"
            );

            if !drop_after_ask {
                let cleared = harness.ask(keeper, &ClearHeld)?;
                harness.settle_blocking();
                assert_eq!(harness.answer(cleared)?, Answered::Yes(Ack));
            }
            harness.settle();
            assert_eq!(
                harness.host().engine().blobs_held(),
                (0, 0),
                "{engine:?} drop={drop_after_ask}: zero leaked pins after forwarding and ask context"
            );
        }
    }

    Ok(())
}

#[test]
fn panicking_blocking_actor_releases_all_held_blobs() -> Result<(), Unheard> {
    // Catches pending or held-blob tracking holding onto buffers or leaking pins when a blocking turn panics.
    for engine in ENGINES {
        let (mut harness, _, keeper) = setup(engine, Some(b"born with blob"), None)?;
        let put_ask = harness.ask(keeper, &PutAndKeep { byte: 0x11, len: 20, hash_now: false })?;
        harness.settle();
        let panic_ask = harness.ask(keeper, &PanicNow)?;
        harness.settle_blocking();

        assert_eq!(harness.answer(put_ask)?, Answered::Yes(Ack));
        assert!(matches!(harness.answer(panic_ask)?, Answered::No(_)));
        harness.settle();
        assert_eq!(
            harness.host().engine().blobs_held(),
            (0, 0),
            "{engine:?}: panicked blocking actor releases every held blob"
        );
    }

    Ok(())
}

#[test]
fn a_blocking_handler_that_holds_and_answers_in_the_same_turn_settles_its_debt_once() -> Result<(), Unheard> {
    // Catches `Turning::land_returned` emitting `Owes::Answers` twice when a blocking handler returning `Later` calls
    // `turn.hold()` and `turn.answer(held)` in the same turn, which would fault and end the blocking actor.
    for engine in ENGINES {
        let (mut harness, _, keeper) = setup(engine, None, None)?;
        let first = harness.ask(keeper, &HoldAndAnswerNow)?;
        harness.settle_blocking();
        assert_eq!(harness.answer(first)?, Answered::Yes(Ack), "{engine:?}: first hold+answer succeeded");

        let second = harness.ask(keeper, &HoldAndAnswerNow)?;
        harness.settle_blocking();
        assert_eq!(harness.answer(second)?, Answered::Yes(Ack), "{engine:?}: actor stayed live for follow-up");
    }

    Ok(())
}

/// Configuration for [`BlobChild`]: a blob handed in at birth.
#[derive(Bound)]
#[kind(name = "aether.test.blocking.blob_child_config")]
struct BlobChildConfig {
    born_with: Bytes,
}

/// Asks [`BlobChild`] to put another blob in state while carrying an incoming blob.
#[derive(Bound)]
#[kind(name = "aether.test.blocking.work_with_blob")]
struct WorkWithBlob {
    incoming: Bytes,
}

/// Order telling [`BlobSupervisor`] to interrupt its blocking child.
#[derive(Plain)]
#[kind(name = "aether.test.blocking.interrupt_child")]
struct InterruptChild;

/// Sync parent owning a blocking [`BlobChild`] so tests can issue `turn.interrupt` on it.
#[derive(Bound)]
#[kind(name = "aether.test.blocking.blob_supervisor")]
struct BlobSupervisor {
    child: ActorRef<BlobChild>,
}

#[actor(spawns(BlobChild))]
impl BlobSupervisor {
    fn begin(config: BlobChildConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let child =
            turn.spawn::<BlobChild>(&0, config).map_err(|_| Fault::of_parts(KindId::of::<PutRefused>(), Vec::new()))?;

        Ok(Self { child })
    }

    #[tell]
    fn interrupt_child(&mut self, _: InterruptChild, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.interrupt(self.child)?;

        Ok(())
    }
}

/// Blocking child holding blobs from birth, `turn.put`, and incoming mail.
#[derive(Bound)]
#[kind(name = "aether.test.blocking.blob_child")]
struct BlobChild {
    born_with: Bytes,
    put_in_begin: Bytes,
    stashed: Option<Bytes>,
}

#[actor(blocking, key = u64, parent = BlobSupervisor)]
impl BlobChild {
    fn begin(config: BlobChildConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let put_in_begin =
            turn.put(pattern(0x55, 32)).map_err(|_| Fault::of_parts(KindId::of::<PutRefused>(), Vec::new()))?;

        Ok(Self { born_with: config.born_with, put_in_begin, stashed: None })
    }

    #[request]
    fn work(&mut self, msg: WorkWithBlob, turn: &mut BlockingTurn<'_, Self>) -> Result<Ack, Fault> {
        let _ = turn.read(&self.born_with);
        let _ = turn.read(&self.put_in_begin);
        let _ = turn.read(&msg.incoming);
        self.stashed = Some(msg.incoming);

        Ok(Ack)
    }
}

#[test]
fn interrupting_idle_or_in_flight_blocking_child_releases_all_held_blobs() -> Result<(), Unheard> {
    // Catches leaked blob pins when a parent interrupts a blocking child while idle (`State::Home`) or while a turn
    // carrying blobs is in flight (`State::Away`).
    for in_flight_turn in [false, true] {
        for engine in ENGINES {
            let Some(parts) = NonZeroUsize::new(engine.0) else {
                panic!("no engine has no parts");
            };
            let mut harness = Harness::bare(Engine::new(parts, 1024, 1 << 20, 1 << 20, engine.1).ready())?;
            let born_with = harness.put(b"born with blob".to_vec())?;
            harness.add_root::<BlobSupervisor>(&(), BlobChildConfig { born_with })?;
            harness.settle();
            let supervisor = harness.root::<BlobSupervisor>();
            let child = harness.state(supervisor)?.child;

            let asked = if in_flight_turn {
                let incoming = harness.put(b"in flight blob".to_vec())?;
                let asked = harness.ask(child, &WorkWithBlob { incoming })?;
                harness.settle();
                Some(asked)
            } else {
                None
            };

            harness.tell(supervisor, &InterruptChild)?;
            harness.settle();
            harness.settle_blocking();

            if let Some(asked) = asked {
                assert!(
                    matches!(harness.answer(asked)?, Answered::No(_)),
                    "{engine:?} in_flight={in_flight_turn}: interrupted ask answered ended"
                );
            }
            assert!(harness.state(child).is_err(), "{engine:?} in_flight={in_flight_turn}: interrupted child ended");
            assert_eq!(
                harness.host().engine().blobs_held(),
                (0, 0),
                "{engine:?} in_flight={in_flight_turn}: zero leaked blob pins after interrupt"
            );
        }
    }

    Ok(())
}
