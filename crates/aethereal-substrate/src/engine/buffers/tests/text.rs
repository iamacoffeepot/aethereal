//! Text put as blobs of text in buffers a turn's pool hands out, measured against text built in a new `String` each
//! turn and put as bytes, and read back as text against bytes checked as UTF-8 on each read (ADR-0042, ADR-0062).

#![allow(
    clippy::print_stdout,
    clippy::disallowed_methods,
    reason = "a measurement prints its table, timed on the machine's clock, which it never asserts on"
)]

use super::*;
use core::fmt::Write;
use std::hint::black_box;
use std::time::Instant;

/// The room a scrawler's first buffer is asked for: more than each later one's, and within twice it, so a buffer kept
/// from the first turn is handed out again, and is told from one made new by its capacity.
const FIRST_ROOM: u64 = 17 << 10;

/// The room each later buffer is asked for, and the bytes of text written into each.
const ROOM: u64 = 16 << 10;

/// How many turns a scrawler writes in.
const TURNS: u64 = 1000;

/// How a scrawler builds its text: in a buffer of text its pool hands out, put as a blob of text, or in a new `String`
/// each turn, put as a blob of bytes, as text crossed before blobs of text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
enum Way {
    Pooled,
    Fresh,
}

/// What a scrawler is told to do: write `left` more turns, the way `way` says.
#[derive(Debug, Clone, Copy, Plain)]
#[kind(name = "aether.test.scrawl")]
struct Scrawl {
    way: Way,
    left: u64,
}

/// A buffer a scrawler wrote in: where it lay, and its capacity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
struct Wrote {
    at: u64,
    capacity: u64,
}

/// An actor that writes [`ROOM`] bytes of text in each of its turns, puts it, reads it back, and lets go of it, so the
/// blob is freed as the turn's step folds; keeping what each buffer it wrote in was like, and how many texts read back
/// as written.
#[derive(Bound)]
#[kind(name = "aether.test.scrawler")]
struct Scrawler {
    took: Vec<Wrote>,
    read_back: u64,
}

#[actor(key = u64)]
impl Scrawler {
    fn begin(scrawl: Scrawl, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        turn.to(turn.me()).send(&scrawl)?;

        Ok(Self { took: Vec::new(), read_back: 0 })
    }

    #[tell]
    fn scrawl(&mut self, scrawl: Scrawl, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Scrawl { way, left } = scrawl;
        if left == 0 {
            return Ok(());
        }
        let first = self.took.is_empty();
        let read = match way {
            Way::Pooled => {
                let room = if first {
                    FIRST_ROOM
                } else {
                    ROOM
                };
                let (doing, pool) = turn.split();
                let mut text = pool.utf8(size(room));
                svg(&mut text);
                self.took.push(Wrote { at: count(text.as_ptr().addr()), capacity: count(text.capacity()) });
                let text = doing.put_utf8(text).map_err(|_| unput())?;
                doing.read_utf8(&text).len()
            }
            Way::Fresh => {
                let mut text = String::with_capacity(size(ROOM));
                svg(&mut text);
                self.took.push(Wrote { at: count(text.as_ptr().addr()), capacity: count(text.capacity()) });
                let bytes = turn.put(text.into_bytes()).map_err(|_| unput())?;
                str::from_utf8(turn.read(&bytes)).map_or(0, str::len)
            }
        };
        self.read_back += u64::from(read == size(ROOM));
        turn.to(turn.me()).send(&Scrawl { way, left: left - 1 })?;

        Ok(())
    }
}

/// The fault of a put refused.
fn unput() -> Fault {
    Fault::of_parts(KindId::of::<Scrawl>(), Vec::new())
}

/// Writes [`ROOM`] bytes of an SVG document's paths into `text`.
fn svg(text: &mut impl Write) {
    const PATH: &str = "<path d=\"M0 0L16 16\"/>\n";
    let room = size(ROOM);
    for at in (0..room).step_by(PATH.len()) {
        let _ = text.write_str(&PATH[..PATH.len().min(room - at)]);
    }
}

/// How many of `took` were made new rather than handed out again: one made new for the room asked has that capacity,
/// and one kept from the first, larger, buffer has the first's, and lies where it lay.
fn made_new(took: &[Wrote]) -> usize {
    let first = took.first().copied();

    took.iter().skip(1).filter(|took| Some(**took) != first).count() + usize::from(first.is_some())
}

/// An engine whose scrawler wrote [`TURNS`] turns the way `way` says, settled, the scrawler, and how long that took on the
/// machine's clock, which only the measurement prints.
fn written(way: Way) -> (Engine, Seated, u128) {
    let mut engine = engine(|setup| setup);
    let started = Instant::now();
    let Ok(id) = engine.add_root::<Scrawler>(&1, Scrawl { way, left: TURNS }) else {
        panic!("the scrawler begins");
    };
    settle(&mut engine);
    let Some(seat) = engine.table().seat(id) else {
        panic!("the scrawler is seated");
    };

    (engine, Seated { id, seat }, started.elapsed().as_micros())
}

/// The state of the scrawler `scrawler`.
fn scrawler(engine: &Engine, scrawler: Seated) -> &Scrawler {
    let Some(scrawler) = engine.state::<Scrawler>(scrawler) else {
        panic!("the scrawler is live");
    };

    scrawler
}

#[test]
fn text_put_from_a_pooled_buffer_comes_back_to_be_written_again_every_turn() {
    // Catches a blob of text's buffer that does not come back to its scrawler as the blob is freed, so each turn makes
    // a new one, and text read back as other than it was written; measured against a new `String` each turn, put as
    // bytes and checked as UTF-8 as it is read back.
    let (pooled, pooled_scrawler, pooled_micros) = written(Way::Pooled);
    let (fresh, fresh_scrawler, fresh_micros) = written(Way::Fresh);
    let (pooled, fresh) = (scrawler(&pooled, pooled_scrawler), scrawler(&fresh, fresh_scrawler));
    let (pooled_new, fresh_new) = (made_new(&pooled.took), made_new(&fresh.took));

    println!("steady-state turns: {TURNS} turns each writing, putting, and reading back {ROOM} bytes of text");
    println!("| mode | buffers made new | buffers handed out again | wall clock micros |");
    println!("|---|---|---|---|");
    println!("| before: new String, put as bytes | {fresh_new} | {} | {fresh_micros} |", fresh.took.len() - fresh_new);
    println!("| after: Pool::utf8, put_utf8 | {pooled_new} | {} | {pooled_micros} |", pooled.took.len() - pooled_new);
    assert_eq!([pooled.read_back, fresh.read_back], [TURNS; 2]);
    assert_eq!(pooled_new, 1, "{:?}", pooled.took);
    assert_eq!(fresh_new, size(TURNS));
}

/// The bytes of the document a reader reads.
const DOCUMENT: usize = 128 << 10;

/// How many times a reader reads its document each way.
const READS: u32 = 10_000;

/// What a reader is told: put the document, then, in the next turn, read it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.read")]
enum Read {
    Put,
    Read,
}

/// An actor that puts one document as text and as bytes, then reads it back [`READS`] times each way, keeping how
/// long each took on the machine's clock, which only the measurement prints, and the bytes it read.
#[derive(Bound)]
#[kind(name = "aether.test.reader")]
struct Reader {
    blobs: Vec<(Utf8, Bytes)>,
    text_nanos: u64,
    bytes_nanos: u64,
    read: Vec<u64>,
}

#[actor(key = u64)]
impl Reader {
    fn begin(read: Read, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        turn.to(turn.me()).send(&read)?;

        Ok(Self { blobs: Vec::new(), text_nanos: 0, bytes_nanos: 0, read: Vec::new() })
    }

    #[tell]
    fn read(&mut self, read: Read, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if read == Read::Put {
            let (doing, pool) = turn.split();
            let mut text = pool.utf8(DOCUMENT);
            while text.len() < DOCUMENT - 64 {
                let _ = writeln!(text, "{{\"path\": \"M0 0L16 16\", \"fill\": \"#ff8800\", \"n\": {}}},", text.len());
            }
            let bytes = doing.put(text.as_bytes().to_vec()).map_err(|_| unput())?;
            let text = doing.put_utf8(text).map_err(|_| unput())?;
            self.blobs.push((text, bytes));
            turn.to(turn.me()).send(&Read::Read)?;
            return Ok(());
        }
        for (text, bytes) in &self.blobs {
            let started = Instant::now();
            let mut read = 0;
            for _ in 0..READS {
                read += black_box(turn.read_utf8(black_box(text))).len();
            }
            self.text_nanos = u64::try_from(started.elapsed().as_nanos()).unwrap_or(u64::MAX);
            self.read.push(count(read));
            let started = Instant::now();
            let mut read = 0;
            for _ in 0..READS {
                read += str::from_utf8(black_box(turn.read(black_box(bytes)))).map_or(0, str::len);
            }
            self.bytes_nanos = u64::try_from(started.elapsed().as_nanos()).unwrap_or(u64::MAX);
            self.read.push(count(read));
        }

        Ok(())
    }
}

#[test]
fn text_read_back_from_a_blob_of_text_is_the_text_put() {
    // Catches a blob of text read back as other text than was put, or as less of it, measured against the same
    // document put as bytes and checked as UTF-8 on each read.
    let mut engine = engine(|setup| setup);
    let Ok(id) = engine.add_root::<Reader>(&1, Read::Put) else {
        panic!("the reader begins");
    };
    settle(&mut engine);
    let Some(seat) = engine.table().seat(id) else {
        panic!("the reader is seated");
    };
    let Some(reader) = engine.state::<Reader>(Seated { id, seat }) else {
        panic!("the reader is live");
    };
    let Some((text, _)) = reader.blobs.first() else {
        panic!("the reader put its document");
    };
    let len = engine.text(text).map_or(0, str::len);
    let per_read = |nanos: u64| nanos / u64::from(READS);
    let millis = |nanos: u64| format!("{}.{:03}", nanos / 1_000_000, nanos % 1_000_000 / 1000);

    println!("repeated reads: a {len}-byte document read {READS} times");
    println!("| mode | nanos per read | total millis |");
    println!("|---|---|---|");
    let (bytes, text) = (reader.bytes_nanos, reader.text_nanos);
    println!("| before: str::from_utf8(read(&bytes)) | {} | {} |", per_read(bytes), millis(bytes));
    println!("| after: read_utf8(&text) | {} | {} |", per_read(text), millis(text));
    assert_eq!(reader.read, [count(len) * u64::from(READS); 2]);
}
