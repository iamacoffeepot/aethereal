//! Text crossing between a guest and a native actor as blobs of text, and the buffers a guest's own memory keeps for
//! its actors' turns (ADR-0042, ADR-0062).

#![allow(
    clippy::print_stdout,
    clippy::disallowed_methods,
    reason = "a measurement prints its table, timed on the machine's clock, which it never asserts on"
)]

use super::*;
use aethereal_actor::Utf8;
use std::time::Instant;

/// The room the scribe's first buffer is asked for: more than each later one's, and within twice it, so a buffer kept
/// from the first turn is handed out again, and is told from one made new by its capacity.
const FIRST_ROOM: u64 = 17 << 10;

/// The room each later buffer is asked for, and the bytes of text written into each.
const ROOM: u64 = 16 << 10;

/// How many buffers the scribe is asked to write.
const SCRIBBLES: u64 = 500;

/// What a scribbler is made from: the echo guest's code, and whether its scribe writes in buffers its pool hands out.
#[derive(aethereal_data::Bound)]
#[kind(name = "aether.test.scribbling")]
struct Scribbling {
    code: Bytes,
    pooled: bool,
}

/// A buffer the scribe wrote in: where it lay in the guest's memory, and its capacity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
struct Took {
    at: u64,
    capacity: u64,
}

/// A native actor that spawns a scribe from the echo guest's code and asks it to write and put text, again on each
/// answer until it has asked [`SCRIBBLES`] times, keeping what each buffer the scribe wrote in was like and how many
/// texts it read back as written; then hands it text of its own to read.
#[derive(aethereal_data::Bound)]
#[kind(name = "aether.test.scribbler")]
struct Scribbler {
    scribe: ActorRef<echo::Scribe>,
    pooled: bool,
    took: Vec<Took>,
    read_back: u64,
    recited: Vec<u64>,
}

#[actor(spawns(echo::Scribe))]
impl Scribbler {
    fn begin(scribbling: Scribbling, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let Scribbling { code, pooled } = scribbling;
        let Ok(scribe) = turn.spawn_from::<echo::Scribe>(Origin::Blob(&code), &(), &echo::ScribeConfig) else {
            return Err(Fault::new(&Doom)?);
        };
        let scribble = echo::Scribble { room: FIRST_ROOM, len: ROOM, pooled };
        turn.to(scribe).ask(&scribble, &Which { at: 0 })?;

        Ok(Self { scribe, pooled, took: Vec::new(), read_back: 0, recited: Vec::new() })
    }

    #[answer]
    fn scribbled(
        &mut self,
        (scribbled, _): (Answered<echo::Scribbled>, Which),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Answered::Yes(echo::Scribbled { at, capacity, text }) = scribbled else {
            return Ok(());
        };
        self.took.push(Took { at, capacity });
        let read = turn.read_utf8(&text);
        let is_written = read.len() == size(ROOM) && read.starts_with("<path d=");
        self.read_back += u64::from(is_written);
        let asked = u64::try_from(self.took.len()).unwrap_or(u64::MAX);
        if asked < SCRIBBLES {
            let scribble = echo::Scribble { room: ROOM, len: ROOM, pooled: self.pooled };
            turn.to(self.scribe).ask(&scribble, &Which { at: asked })?;
            return Ok(());
        }
        let text = recital(turn)?;
        turn.to(self.scribe).ask(&echo::Recite { text }, &Which { at: asked })?;

        Ok(())
    }

    #[answer]
    fn recited(&mut self, (pong, _): (Answered<echo::Pong>, Which)) -> Result<(), Fault> {
        if let Answered::Yes(pong) = pong {
            self.recited.push(pong.n);
        }

        Ok(())
    }
}

/// Text of more characters than bytes, written in a buffer the turn's pool hands out, and put.
fn recital(turn: &mut Turn<'_, Scribbler>) -> Result<Utf8, Fault> {
    let (turn, pool) = turn.split();
    let mut text = pool.utf8(64);
    text.push_str("  Grüße, WÖRLD ✓  ");
    text.trim_in_place();
    text.make_ascii_lowercase();

    turn.put_utf8(text).map_err(|_| Fault::new(&Doom).unwrap_or_else(Fault::from))
}

/// `value` as a `usize`.
fn size(value: u64) -> usize {
    usize::try_from(value).unwrap_or(usize::MAX)
}

/// An engine running the echo guest, a scribbler its scribe writes for with buffers its pool hands out when `pooled`,
/// settled, and how long that took on the machine's clock, which only the measurement prints.
fn scribbled(pooled: bool) -> (Engine, ActorId, u128) {
    let Some(parts) = NonZeroUsize::new(4) else {
        panic!("four is not zero");
    };
    let (mut engine, code) = with_echo(Engine::new(parts, 1024, 0, 64 << 20, 64));
    let started = Instant::now();
    let Ok(scribbler) = engine.add_root::<Scribbler>(&(), Scribbling { code, pooled }) else {
        panic!("the scribbler begins");
    };
    settle(&mut engine);

    (engine, scribbler, started.elapsed().as_micros())
}

/// How many of `took` were made new rather than handed out again: one made new for the room asked has that capacity,
/// and one kept from the first, larger, buffer has the first's.
fn made_new(took: &[Took]) -> usize {
    let first = took.first().copied();

    took.iter().skip(1).filter(|took| Some(**took) != first).count() + usize::from(first.is_some())
}

#[test]
fn a_guest_s_text_is_read_by_a_native_actor_as_written_and_its_text_by_the_guest() {
    // Catches text a guest puts that its host keeps as other bytes than it wrote, or refuses, and text a native actor
    // puts that the guest reads back as other characters: the recital's fourteen characters are nineteen bytes.
    let (engine, scribbler, _) = scribbled(true);
    let scribbler = state::<Scribbler>(&engine, scribbler);

    assert_eq!(scribbler.read_back, SCRIBBLES);
    assert_eq!(scribbler.recited, [14]);
}

#[test]
fn a_guest_s_turns_write_in_the_same_buffer_its_memory_keeps() {
    // Catches a guest's pool that keeps nothing, as one that makes each buffer new and frees it as it drops does, so
    // every turn allocates again; and a buffer its host copied a blob out of dropped rather than kept for the next turn.
    let (pooled, pooled_scribbler, pooled_micros) = scribbled(true);
    let (fresh, fresh_scribbler, fresh_micros) = scribbled(false);
    let pooled = &state::<Scribbler>(&pooled, pooled_scribbler).took;
    let fresh = &state::<Scribbler>(&fresh, fresh_scribbler).took;
    let (pooled_new, fresh_new) = (made_new(pooled), made_new(fresh));

    println!("guest local spares across {SCRIBBLES} turns of {ROOM} bytes of text, each put as a blob of text");
    println!("| mode | buffers made new | buffers handed out again | wall clock micros |");
    println!("|---|---|---|---|");
    println!("| before: each made new | {fresh_new} | {} | {fresh_micros} |", fresh.len() - fresh_new);
    println!("| after: guest spares | {pooled_new} | {} | {pooled_micros} |", pooled.len() - pooled_new);
    assert_eq!([pooled.len(), fresh.len()], [size(SCRIBBLES); 2]);
    assert_eq!(pooled_new, 1, "{pooled:?}");
    assert_eq!(fresh_new, size(SCRIBBLES));
}
