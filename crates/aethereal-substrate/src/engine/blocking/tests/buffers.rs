//! The buffers a blocking actor keeps, handed back to it as the blobs it put are freed (ADR-0042, ADR-0072).

use super::*;
use aethereal_actor::PoolStats;

/// Asks a [`Presser`] for a blob built in a buffer with room for `room` bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.blocking.press")]
struct Press {
    room: u64,
}

/// The blob a [`Presser`] built.
#[derive(Bound)]
#[kind(name = "aether.test.blocking.pressed")]
struct Pressed {
    bytes: Bytes,
}

/// A blocking actor that builds each blob in a buffer of its pool.
#[derive(Debug, Plain)]
#[kind(name = "aether.test.blocking.presser")]
struct Presser;

#[actor(blocking)]
impl Presser {
    fn begin(_: Blank) -> Result<Self, Fault> {
        Ok(Self)
    }

    #[request]
    fn press(&mut self, press: Press, turn: &mut BlockingTurn<'_, Self>) -> Result<Pressed, Fault> {
        let room = usize::try_from(press.room).unwrap_or(usize::MAX);
        let (turn, pool) = turn.split();
        let mut buffer = pool.buffer(room);
        buffer.resize(room, 7);
        let bytes = turn.put(buffer).map_err(|_| Fault::bare::<Blank>())?;

        Ok(Pressed { bytes })
    }
}

#[test]
fn a_blocking_actor_builds_in_the_buffers_of_the_blobs_it_put_once_they_are_freed() -> Result<(), Unheard> {
    // Catches a freed blob's buffer kept at the blocking actor's seat, where its stand-in is and its turns never reach,
    // so each turn allocates: whether it was freed while the actor was idle, or while a turn had it away with another
    // waiting.
    let mut harness = Harness::bare(Engine::new(NonZeroUsize::MIN, 1024, 1 << 20, 1 << 20, 0).ready())?;
    harness.add_root::<Presser>(&(), Blank)?;
    let presser = harness.root::<Presser>();
    let press = Press { room: 4096 };

    let first = harness.ask(presser, &press)?;
    harness.settle_blocking();
    let held = harness.answer(first)?;
    let second = harness.ask(presser, &press)?;
    let third = harness.ask(presser, &press)?;
    harness.settle();
    drop(held);
    harness.step();
    harness.settle_blocking();
    assert_eq!(
        harness.pool_stats(presser).reused_buffers,
        1,
        "the third takes the first's, freed in the second's turn"
    );

    drop(harness.answers((second, third))?);
    harness.step();
    let fourth = harness.ask(presser, &press)?;
    harness.settle_blocking();
    drop(harness.answer(fourth)?);
    let PoolStats { allocated_buffers, reused_buffers, .. } = harness.pool_stats(presser);
    assert_eq!((allocated_buffers, reused_buffers), (2, 2));

    Ok(())
}
