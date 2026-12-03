//! A scribe, which writes text into a buffer and puts it as a blob of text, and reads the text of blobs it is handed: a
//! guest's side of text crossing between actors, and of the buffers its own memory keeps (ADR-0062).

use crate::{Pong, Shut};
use aethereal_actor::{Anywhere, Fault, Portability, Turn, Utf8, actor};
use aethereal_data::{Bound, Plain};

/// Asks a scribe to write `len` bytes of text into a buffer with room for `room` bytes and put it: one its pool hands
/// out when `pooled`, and otherwise one made new, as a guest's pool made each before it kept any.
#[derive(Plain)]
#[kind(name = "aether.guest.scribble")]
pub struct Scribble {
    pub room: u64,
    pub len: u64,
    pub pooled: bool,
}

/// What a scribe wrote: where its buffer lay in the guest's memory, the buffer's capacity, and the blob of text put
/// from it.
#[derive(Bound)]
#[kind(name = "aether.guest.scribbled")]
pub struct Scribbled {
    pub at: u64,
    pub capacity: u64,
    pub text: Utf8,
}

/// Asks a scribe to read the text of `text`, which it answers with a pong of how many characters it holds.
#[derive(Bound)]
#[kind(name = "aether.guest.recite")]
pub struct Recite {
    pub text: Utf8,
}

/// What a scribe is made from: nothing.
#[derive(Plain)]
#[kind(name = "aether.guest.scribe_config")]
pub struct ScribeConfig;

/// An actor that writes text and puts it, and reads text it is handed, counting what it wrote.
#[derive(Bound, Portability)]
#[kind(name = "aether.guest.scribe")]
pub struct Scribe {
    written: u64,
}

#[actor(parent = Anywhere)]
impl Scribe {
    fn begin(_: ScribeConfig) -> Result<Self, Fault> {
        Ok(Self { written: 0 })
    }

    #[request]
    fn scribble(&mut self, scribble: Scribble, turn: &mut Turn<'_, Self>) -> Result<Scribbled, Fault> {
        let Scribble { room, len, pooled } = scribble;
        let (room, len) = (size(room), size(len));
        let (turn, pool) = turn.split();
        let put = if pooled {
            let mut text = pool.utf8(room);
            write(&mut text, len);
            let (at, capacity) = (count(text.as_ptr().addr()), count(text.capacity()));
            turn.put_utf8(text).map(|text| Scribbled { at, capacity, text })
        } else {
            let mut text = String::with_capacity(room);
            write(&mut text, len);
            let (at, capacity) = (count(text.as_ptr().addr()), count(text.capacity()));
            turn.put_utf8_owned(text).map(|text| Scribbled { at, capacity, text })
        };
        self.written += 1;

        put.map_err(|_| Fault::new(&Shut).unwrap_or_else(Fault::from))
    }

    #[request]
    fn recite(&mut self, recite: Recite, turn: &mut Turn<'_, Self>) -> Result<Pong, Fault> {
        let characters = turn.read_utf8(&recite.text).chars().count();

        Ok(Pong { n: count(characters) })
    }
}

/// Writes `len` bytes of text into `text`.
fn write(text: &mut (impl core::fmt::Write + ?Sized), len: usize) {
    const LINE: &str = "<path d=\"M0 0L16 16\"/>\n";
    for at in (0..len).step_by(LINE.len()) {
        let _ = text.write_str(&LINE[..LINE.len().min(len - at)]);
    }
}

/// `value` as a `usize`.
fn size(value: u64) -> usize {
    usize::try_from(value).unwrap_or(usize::MAX)
}

/// `value` as a `u64`.
fn count(value: usize) -> u64 {
    u64::try_from(value).unwrap_or(u64::MAX)
}
