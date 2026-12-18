//! A blob: a buffer of bytes the engine holds and nobody changes, and the references that pin it (ADR-0014).

use crate::{Refused, Seated, Spares};
use aethereal_data::Digest;
use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::mem;
use core::str;

/// Which blob a reference pins: the engine that holds it, and a number that engine gave it when it was put and gives
/// no other (ADR-0014).
///
/// It names a blob in its own engine only, and a process may hold several engines. A blob that crosses to another
/// engine is named there by its content's hash.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BlobId {
    engine: u32,
    bits: u64,
}

impl BlobId {
    /// The id of the blob numbered `bits` in the engine numbered `engine`.
    #[must_use]
    pub const fn new(engine: u32, bits: u64) -> Self {
        Self { engine, bits }
    }

    /// The engine that holds the blob.
    #[must_use]
    pub const fn engine(self) -> u32 {
        self.engine
    }

    /// Its number in that engine.
    #[must_use]
    pub const fn bits(self) -> u64 {
        self.bits
    }

    /// The id a job gives the `index`th blob it puts in the engine numbered `engine`: under a writer no engine has, so
    /// it names no blob the engine holds, and a change to its pins changes nothing (ADR-0018).
    #[must_use]
    pub const fn made(engine: u32, index: u64) -> Self {
        Self { engine, bits: MADE << PUT_BITS | index }
    }

    /// Which of the blobs a job put it names, when a job gave it.
    #[must_use]
    pub const fn made_index(self) -> Option<u64> {
        let is_made = self.bits >> PUT_BITS == MADE;
        if is_made {
            Some(self.bits & ((1 << PUT_BITS) - 1))
        } else {
            None
        }
    }
}

/// How many bits of a blob's id count the puts of its writer: the bits above them name the writer.
const PUT_BITS: u32 = 48;

/// The writer a job's own blobs and resources are numbered under, which no engine's writers reach (ADR-0018).
const MADE: u64 = (1 << (u64::BITS - PUT_BITS)) - 1;

/// The ticket a job gives the `index`th resource it hands: under the writer its blobs are numbered under, so it names
/// no resource the engine keeps until the engine writes the resource's own ticket over it (ADR-0018).
#[must_use]
pub const fn handed_ticket(index: u64) -> u64 {
    MADE << PUT_BITS | index
}

/// Which of the resources a job handed `ticket` names, when a job gave it.
#[must_use]
pub const fn handed_index(ticket: u64) -> Option<u64> {
    let is_handed = ticket >> PUT_BITS == MADE;
    if is_handed {
        Some(ticket & ((1 << PUT_BITS) - 1))
    } else {
        None
    }
}

/// Who put a blob: whose buffer it goes back to once the blob is freed (ADR-0042).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Maker {
    /// The chassis, between steps, which keeps no buffer: the blob's is freed with it.
    Chassis,
    /// The actor this names, in one of its turns or by a job it ran, which keeps the buffer to put in again.
    Actor(Seated),
}

/// What a blob holds, in the buffer it was put in: bytes, or text, which was proven UTF-8 as it was built and is never
/// checked again (ADR-0014, ADR-0062).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stored {
    /// Bytes, put as a [`Bytes`](crate::Bytes) blob.
    Bytes(Vec<u8>),
    /// Text, put as a [`Utf8`](crate::Utf8) blob.
    Text(String),
}

impl Stored {
    /// Its bytes, of either.
    #[must_use]
    pub fn bytes(&self) -> &[u8] {
        match self {
            Self::Bytes(bytes) => bytes,
            Self::Text(text) => text.as_bytes(),
        }
    }

    /// Its text. Bytes that were put as no text read as their longest prefix that is: only a reference a guest forged
    /// over a blob of bytes reaches them as text, and a read of text is never refused (ADR-0062).
    #[must_use]
    pub fn text(&self) -> &str {
        match self {
            Self::Text(text) => text,
            Self::Bytes(bytes) => text_prefix(bytes),
        }
    }

    /// The capacity of its buffer, which the budget for blobs counts, as the buffer is kept whole.
    #[must_use]
    pub fn capacity(&self) -> usize {
        match self {
            Self::Bytes(bytes) => bytes.capacity(),
            Self::Text(text) => text.capacity(),
        }
    }

    /// Its buffer, as bytes, to go back to its maker once the blob is freed (ADR-0042).
    #[must_use]
    pub fn into_bytes(self) -> Vec<u8> {
        match self {
            Self::Bytes(bytes) => bytes,
            Self::Text(text) => text.into_bytes(),
        }
    }

    /// `bytes` as stored: as text when they are UTF-8, checked once, and as bytes otherwise. For a copy a guest takes of
    /// a blob, which does not say which it was put as.
    #[must_use]
    pub fn checked(bytes: Vec<u8>) -> Self {
        match String::from_utf8(bytes) {
            Ok(text) => Self::Text(text),
            Err(bytes) => Self::Bytes(bytes.into_bytes()),
        }
    }
}

/// A blob's bytes, of either: what a job hands on to code that takes any bytes it can borrow, such as a file laid out
/// over a shared blob (ADR-0018).
impl AsRef<[u8]> for Stored {
    fn as_ref(&self) -> &[u8] {
        self.bytes()
    }
}

/// The longest prefix of `bytes` that is UTF-8.
#[cold]
pub fn text_prefix(bytes: &[u8]) -> &str {
    let valid = match str::from_utf8(bytes) {
        Ok(text) => return text,
        Err(error) => error.valid_up_to(),
    };

    str::from_utf8(&bytes[..valid]).unwrap_or_default()
}

/// One blob a writer has put in a step: what it holds, in the buffer it was put in, and who put it.
#[derive(Debug)]
struct Put {
    stored: Arc<Stored>,
    maker: Maker,
}

/// The blobs one writer has put in a step, held until the step folds, the hashes its turns computed in the step, and
/// the room it has left in the step's share of the budget for blobs (ADR-0014); and how many resources its turns have
/// kept (ADR-0010).
///
/// The engine keeps one for each writer from step to step, so the puts it counts give each blob an id no other blob
/// has had, and the resources it counts each a ticket no other resource of the engine has had.
#[derive(Debug)]
#[cfg_attr(not(feature = "std"), expect(dead_code, reason = "blobs are put only where their pins can be noted"))]
pub struct Puts {
    /// The engine the writer writes for.
    engine: u32,
    /// The writer, in the high bits of each id it gives.
    writer: u64,
    /// How many blobs the writer has put, ever.
    made: u64,
    /// How many resources the writer's turns have kept, ever.
    kept: u64,
    /// The bytes the writer may still put in this step, counted by the capacity of the buffers put.
    room: usize,
    /// What it has put in this step, under its ids' bits.
    held: BTreeMap<u64, Put>,
    /// Who takes in what it puts.
    putter: Putter,
    /// The buffers a guest's host copied out of in this call, emptied, for the guest to take back into its own pool
    /// (ADR-0042, ADR-0062): none for a writer the store takes from, which keeps each buffer with its blob.
    copied: Spares,
    /// The hashes its turns computed in this step, of blobs it put or the store holds, for the store to keep. Two
    /// writers, or two turns, may hash one blob in a step, and the store keeps the one hash they all compute.
    hashed: Vec<(BlobId, Digest)>,
}

impl Puts {
    /// The puts of the writer numbered `writer` in the engine numbered `engine`, with `room` bytes to put.
    ///
    /// # Panics
    ///
    /// Panics for a writer numbered past what an id's high bits hold, which no engine has.
    #[must_use]
    pub fn new(engine: u32, writer: usize, room: usize) -> Self {
        let Ok(writer) = u64::try_from(writer) else {
            panic!("no engine has more writers than an id's high bits number");
        };
        assert!(writer < MADE, "no engine has more writers than an id's high bits number");

        let held = BTreeMap::new();

        let (putter, copied) = (Putter::Writer, Spares::new());

        Self { engine, writer, made: 0, kept: 0, room, held, hashed: Vec::new(), putter, copied }
    }

    /// Puts a guest's host takes in, in a call out, for a guest whose turns cannot reach the engine's store (ADR-0015):
    /// `bytes` copies bytes out, and `text` copies text out, which the host keeps as text (ADR-0062). The buffers they
    /// copy out of are kept, up to `most_kept_bytes`, for the guest to take back with [`Self::take_copied`].
    #[must_use]
    pub fn of_host(host: HostPuts, most_kept_bytes: usize) -> Self {
        Self { putter: Putter::Host { host, most_kept_bytes }, ..Self::new(0, 0, 0) }
    }

    /// Whether a guest's host takes them in.
    #[must_use]
    pub const fn is_of_host(&self) -> bool {
        matches!(self.putter, Putter::Host { .. })
    }

    /// Takes the buffers a guest's host copied out of since this was last asked, emptied, for the guest's own pool to
    /// hand out again (ADR-0042, ADR-0062).
    pub fn take_copied(&mut self) -> Spares {
        mem::take(&mut self.copied)
    }

    /// A ticket for a resource kept, which no other resource of the engine has had: the writer in its high bits, and
    /// its count of what it has kept below (ADR-0010).
    ///
    /// # Panics
    ///
    /// Panics past `2^48` resources kept by one writer, which no engine lives to keep.
    pub fn ticket(&mut self) -> u64 {
        assert!(self.kept + 1 < 1 << PUT_BITS, "no writer keeps 2^48 resources");
        self.kept += 1;

        self.writer << PUT_BITS | self.kept
    }

    /// Gives the writer `room` bytes to put in the coming step.
    pub const fn give_room(&mut self, room: usize) {
        self.room = room;
    }

    /// The bytes of the blob `id` names, when this writer put it in this step.
    #[must_use]
    pub fn read(&self, id: BlobId) -> Option<&[u8]> {
        self.stored(id).map(Stored::bytes)
    }

    /// What the blob `id` names holds, when this writer put it in this step.
    #[must_use]
    pub fn stored(&self, id: BlobId) -> Option<&Stored> {
        self.held.get(&id.bits()).map(|put| &*put.stored)
    }

    /// A shared handle to the blob `id` names and any hash recorded for it, when this writer put it in this step
    /// (ADR-0014, ADR-0072).
    #[cfg(feature = "std")]
    #[must_use]
    pub fn shared(&self, id: BlobId) -> Option<(Arc<Stored>, Option<Digest>)> {
        let put = self.held.get(&id.bits())?;
        let hash = self.hashed.iter().rev().find(|(hashed, _)| *hashed == id).map(|(_, hash)| *hash);

        Some((Arc::clone(&put.stored), hash))
    }

    /// Notes that the blob `id` names has the hash `hash`, for the store to keep.
    pub fn hashed(&mut self, id: BlobId, hash: Digest) {
        self.hashed.push((id, hash));
    }

    /// Takes the hashes computed in this step, each with its blob's id, for the store to keep, leaving none.
    pub fn take_hashed(&mut self) -> impl Iterator<Item = (BlobId, Digest)> + '_ {
        self.hashed.drain(..)
    }

    /// Hands the blobs put since they were last taken, and the hashes computed, to `to`, whose writer the store takes
    /// them in from under the ids they were put with: a blocking actor's own puts, handed to the turn it lands in
    /// (ADR-0072). It keeps its counts, so the next it puts has an id no blob has had.
    pub fn hand_over(&mut self, to: &mut Self) {
        let mut held = mem::take(&mut self.held);
        let engine = self.engine;
        debug_assert!(held.is_empty() || engine == to.engine, "blobs are handed over within their engine");
        to.held.append(&mut held);
        to.hashed.append(&mut self.hashed);
    }

    /// Takes the blobs put in this step, each with its id and who put it, for the store to take in, leaving none held.
    pub fn take(&mut self) -> impl Iterator<Item = (BlobId, Arc<Stored>, Maker)> + '_ {
        let held = mem::take(&mut self.held);

        let engine = self.engine;

        held.into_iter().map(move |(bits, put)| (BlobId::new(engine, bits), put.stored, put.maker))
    }

    /// Holds `stored`, put by `maker`, as a new blob, in the buffer it came in, and answers with its id: refused when
    /// the buffer's capacity would take the writer past its room, with `stored` handed back whole, for its maker to
    /// keep. A guest's host copies it out instead, and the buffer is kept for the guest to hand out again, whether the
    /// host took it or refused it, so nothing is handed back.
    ///
    /// # Panics
    ///
    /// Panics past `2^48` puts by one writer, which no engine lives to make.
    #[cfg_attr(not(feature = "std"), expect(dead_code, reason = "blobs are put only where their pins can be noted"))]
    fn put(&mut self, stored: Stored, maker: Maker) -> Result<BlobId, (Refused, Option<Stored>)> {
        if let Putter::Host { host, most_kept_bytes } = self.putter {
            let put = match &stored {
                Stored::Bytes(bytes) => (host.bytes)(bytes),
                Stored::Text(text) => (host.text)(text),
            };
            self.copied.keep(stored.into_bytes(), most_kept_bytes);
            return put.map_err(|refused| (refused, None));
        }
        // The buffer is kept whole, so the store holds its capacity, not only the bytes in it.
        let size = stored.capacity();
        let fits = size <= self.room;
        if !fits {
            return Err((Refused::NoRoom, Some(stored)));
        }
        assert!(self.made < 1 << PUT_BITS, "no writer puts 2^48 blobs");
        self.room -= size;
        let id = BlobId::new(self.engine, self.writer << PUT_BITS | self.made);
        self.made += 1;
        self.held.insert(id.bits(), Put { stored: Arc::new(stored), maker });

        Ok(id)
    }
}

/// Who takes in what one writer puts.
#[derive(Debug, Clone, Copy)]
enum Putter {
    /// The writer itself, for the store to take in as its step folds.
    Writer,
    /// A guest's host, in a call out, which answers with the blob's id; the buffer copied out of is kept, up to
    /// `most_kept_bytes`, for the guest.
    Host { host: HostPuts, most_kept_bytes: usize },
}

/// The calls out a guest puts blobs through, which copy them into its host's store and answer with each one's id
/// (ADR-0015, ADR-0062).
#[derive(Debug, Clone, Copy)]
pub struct HostPuts {
    /// Copies bytes out, which the host keeps as bytes.
    pub bytes: fn(&[u8]) -> Result<BlobId, Refused>,
    /// Copies text out, which the host checks is UTF-8 once, as it comes from a guest, and keeps as text.
    pub text: fn(&str) -> Result<BlobId, Refused>,
}

#[cfg(feature = "std")]
pub use pinned::{Bytes, Pinning, Utf8, pins, within};

#[cfg(feature = "std")]
mod pinned {
    use super::{BlobId, Maker, Puts, Stored};
    use crate::Refused;
    use crate::{Actors, Within};
    use aethereal_data::{
        Boundary, Decode, DecodeError, Element, Encode, EncodeError, Field, Reader, Schema, Shape, Writer,
    };
    use alloc::string::String;
    use alloc::vec::Vec;
    use core::mem;

    /// A pin on one blob: while any reference to a blob is held, the blob is kept (ADR-0014).
    ///
    /// A clone is one more pin, and a drop takes one away. Neither changes a
    /// count other threads read: each is noted in a buffer its thread keeps, and
    /// the engine sums the notes when its step folds.
    ///
    /// Only this crate makes one from an id: a put, a clone, and a read out of
    /// bytes that hold its pin are the only ways one comes to be (ADR-0014). It
    /// is laid out as its id, so code that must stand in for a guest that
    /// does not keep the rules, as a test's does, forges one only by `unsafe`.
    #[derive(Debug, PartialEq, Eq)]
    #[repr(transparent)]
    pub struct Bytes {
        id: BlobId,
    }

    impl Bytes {
        /// A new pin on the blob `id` names.
        ///
        /// For the engine, which pins a blob as it is put and as a reference to it is read out of bytes that hold
        /// its pin: no code outside it names a blob it was not given.
        #[must_use]
        pub(crate) fn pin(id: BlobId) -> Self {
            pins::change(id, 1);

            Self { id }
        }

        /// The blob it pins.
        #[must_use]
        pub const fn id(&self) -> BlobId {
            self.id
        }
    }

    /// A reference is its blob's id in bytes.
    impl Schema for Bytes {
        const SHAPE: Shape = Shape::Struct {
            name: "Bytes",
            fields: &[Field { name: "engine", shape: u32::SHAPE }, Field { name: "id", shape: u64::SHAPE }],
        };
    }

    /// An actor's state holds its references as their ids, and the bytes keep a pin on each one's blob beside them
    /// (ADR-0014). One read back out of them is a copy of the pin they keep, so it is a pin of its own on a blob that
    /// was kept; a reference to a blob they keep no pin on is refused.
    impl Encode<Within> for Bytes {
        fn encode(&self, out: &mut Writer<'_, Within>) -> Result<(), EncodeError> {
            out.offers().hold(self.clone());
            self.id.engine().encode(out)?;
            self.id.bits().encode(out)
        }
    }

    impl Decode<Within> for Bytes {
        fn decode(input: &mut Reader<'_, Within>) -> Result<Self, DecodeError> {
            let engine = u32::decode(input)?;
            let id = BlobId::new(engine, u64::decode(input)?);

            input.offers().pin(id).ok_or(DecodeError::Unheld)
        }
    }

    /// A reference in mail is its blob's id in bytes, and the mail holds a pin of its own while it is in flight:
    /// the writer keeps it, at where the reference's bytes begin, beside the bytes it writes (ADR-0014). The receiver
    /// that reads it back takes a pin of its own, and the mail's goes with the mail.
    impl Encode<Actors> for Bytes {
        fn encode(&self, out: &mut Writer<'_, Actors>) -> Result<(), EncodeError> {
            let at = u32::try_from(out.bytes().len()).unwrap_or(u32::MAX);
            out.offers().hold(at, self.clone());
            self.id.engine().encode(out)?;
            self.id.bits().encode(out)
        }
    }

    /// The receiver's reference is a copy of the pin the mail holds at where the reference begins; one with no pin
    /// there is refused.
    impl Decode<Actors> for Bytes {
        fn decode(input: &mut Reader<'_, Actors>) -> Result<Self, DecodeError> {
            let at = input.input().as_ptr().addr();
            let engine = u32::decode(input)?;
            let id = BlobId::new(engine, u64::decode(input)?);

            input.offers().pin(at, id).ok_or(DecodeError::Unheld)
        }
    }

    impl<B: Boundary> Element<B> for Bytes {}

    /// A pin some bytes hold, and where in them the reference it is for begins.
    pub type Pinning = (u32, Bytes);

    /// The pins among `held`, kept in the order of where they lie, that lie within the `len` bytes from `start`.
    #[must_use]
    pub fn within(held: &[Pinning], start: u32, len: u32) -> &[Pinning] {
        let end = start.saturating_add(len);
        let first = held.partition_point(|(at, _)| *at < start);
        let past = held.partition_point(|(at, _)| *at < end);

        &held[first..past]
    }

    impl Clone for Bytes {
        fn clone(&self) -> Self {
            Self::pin(self.id)
        }
    }

    impl Drop for Bytes {
        fn drop(&mut self) {
            pins::change(self.id, -1);
        }
    }

    /// A pin on one blob that holds text: UTF-8 proven as it was built, read back as `&str` with no check, as a
    /// [`Bytes`] is read back as bytes (ADR-0062). It pins, clones, and crosses as a [`Bytes`] does, and is one, seen
    /// as its bytes, with [`Self::as_bytes`].
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct Utf8 {
        blob: Bytes,
    }

    impl Utf8 {
        /// The blob it pins.
        #[must_use]
        pub const fn id(&self) -> BlobId {
            self.blob.id
        }

        /// The same pin, on the same blob, seen as its bytes: to read them, hash them, or hand them on where bytes
        /// are asked for, with no copy.
        #[must_use]
        pub const fn as_bytes(&self) -> &Bytes {
            &self.blob
        }
    }

    impl From<Utf8> for Bytes {
        /// The pin of `text`, seen as its bytes from then on.
        fn from(text: Utf8) -> Self {
            text.blob
        }
    }

    /// A reference to text is its blob's id in bytes, as a [`Bytes`] is, under a name of its own.
    impl Schema for Utf8 {
        const SHAPE: Shape = Shape::Struct {
            name: "Utf8",
            fields: &[Field { name: "engine", shape: u32::SHAPE }, Field { name: "id", shape: u64::SHAPE }],
        };
    }

    /// Written, and read back, as its pin is: the bytes keep a pin on its blob beside them, as they do a [`Bytes`]'s.
    impl Encode<Within> for Utf8 {
        fn encode(&self, out: &mut Writer<'_, Within>) -> Result<(), EncodeError> {
            self.blob.encode(out)
        }
    }

    impl Decode<Within> for Utf8 {
        fn decode(input: &mut Reader<'_, Within>) -> Result<Self, DecodeError> {
            Bytes::decode(input).map(|blob| Self { blob })
        }
    }

    /// Written in mail, and read out of it, as its pin is: the mail holds a pin of its own where it begins.
    impl Encode<Actors> for Utf8 {
        fn encode(&self, out: &mut Writer<'_, Actors>) -> Result<(), EncodeError> {
            self.blob.encode(out)
        }
    }

    impl Decode<Actors> for Utf8 {
        fn decode(input: &mut Reader<'_, Actors>) -> Result<Self, DecodeError> {
            Bytes::decode(input).map(|blob| Self { blob })
        }
    }

    impl<B: Boundary> Element<B> for Utf8 {}

    impl Puts {
        /// Puts `bytes`, put by `maker`, as a new blob and answers with the first pin on it: refused when they would
        /// take the writer past its room. The blob's buffer goes back to `maker` once it is freed (ADR-0042).
        ///
        /// # Errors
        ///
        /// [`Refused::NoRoom`] when the bytes would take the writer past its room.
        pub fn pinned(&mut self, bytes: Vec<u8>, maker: Maker) -> Result<Bytes, Refused> {
            self.put(Stored::Bytes(bytes), maker).map(Bytes::pin).map_err(|(refused, _)| refused)
        }

        /// Puts the text `text` holds, put by `maker`, as a new blob that holds it as text, and answers with the first
        /// pin on it, as [`Self::pinned`] puts bytes: its buffer is taken out of `text`, never copied or checked again.
        /// Refused, the buffer is put back in `text`, for whoever holds it to keep (ADR-0042, ADR-0062).
        ///
        /// # Errors
        ///
        /// [`Refused::NoRoom`] when the text would take the writer past its room.
        pub fn pinned_utf8(&mut self, text: &mut String, maker: Maker) -> Result<Utf8, Refused> {
            match self.put(Stored::Text(mem::take(text)), maker) {
                Ok(id) => Ok(Utf8 { blob: Bytes::pin(id) }),
                Err((refused, back)) => {
                    if let Some(Stored::Text(back)) = back {
                        *text = back;
                    }
                    Err(refused)
                }
            }
        }
    }

    /// Where the changes to blobs' pins are noted until the engine sums them (ADR-0014).
    ///
    /// A thread the engine runs a step's turns on opens a buffer of its own
    /// for them, and takes it back when they are done. A thread that runs a job
    /// pushes them onto its engine's queue while it runs the job (ADR-0018). A
    /// change made on any other thread, or on one with no buffer open, goes to
    /// one buffer they share.
    pub mod pins {
        use crate::BlobId;
        use alloc::sync::Arc;
        use alloc::vec::Vec;
        use core::cell::RefCell;
        use core::mem;
        use crossbeam_queue::SegQueue;
        use std::collections::BTreeMap;
        use std::sync::{Mutex, PoisonError};

        /// One change to one blob's pins: one more, or one fewer.
        pub type Change = (BlobId, i64);

        /// Where the changes to one engine's pins made while its jobs run go: a queue no one waits on, so a thread
        /// running a job never waits for another, nor for the engine, and the engine never waits for it (ADR-0018).
        pub type Queue = Arc<SegQueue<Change>>;

        /// Whether this thread has a buffer of its own open, and for which engine.
        enum Buffer {
            Closed,
            Open {
                engine: u32,
                changes: Vec<Change>,
            },
            /// Open for the changes of every engine: a guest's, which holds references of whatever engine its host
            /// runs in (ADR-0015).
            #[cfg(feature = "guest")]
            Every {
                changes: Vec<Change>,
            },
            /// Pushing the changes of one engine onto its queue, while a job of it runs.
            Queued {
                engine: u32,
                queue: Queue,
            },
        }

        std::thread_local! {
            static OWN: RefCell<Buffer> = const { RefCell::new(Buffer::Closed) };
        }

        /// The changes made where no buffer for their engine was open, by engine.
        static SHARED: Mutex<BTreeMap<u32, Vec<Change>>> = Mutex::new(BTreeMap::new());

        /// Notes that the blob `id` names has `by` more pins.
        pub(crate) fn change(id: BlobId, by: i64) {
            // A thread being torn down has no buffer left to borrow, and its changes go where unbuffered ones do.
            let noted = OWN.try_with(|own| match &mut *own.borrow_mut() {
                Buffer::Open { engine, changes } if *engine == id.engine() => {
                    changes.push((id, by));
                    true
                }
                #[cfg(feature = "guest")]
                Buffer::Every { changes } => {
                    changes.push((id, by));
                    true
                }
                Buffer::Queued { engine, queue } if *engine == id.engine() => {
                    queue.push((id, by));
                    true
                }
                Buffer::Open { .. } | Buffer::Queued { .. } | Buffer::Closed => false,
            });
            let is_noted = noted.unwrap_or(false);
            if !is_noted {
                SHARED.lock().unwrap_or_else(PoisonError::into_inner).entry(id.engine()).or_default().push((id, by));
            }
        }

        /// Opens a buffer of this thread's own for the changes to the pins of the engine numbered `engine`, made on it
        /// until [`close`]: `room`, emptied and kept for its room.
        pub fn open(engine: u32, room: Vec<Change>) {
            debug_assert!(room.is_empty(), "a buffer is opened empty");
            OWN.with(|own| *own.borrow_mut() = Buffer::Open { engine, changes: room });
        }

        /// Closes this thread's buffer and answers with the changes made on it since [`open`]: none when it had no
        /// buffer open.
        #[must_use]
        pub fn close() -> Vec<Change> {
            OWN.with(|own| match mem::replace(&mut *own.borrow_mut(), Buffer::Closed) {
                Buffer::Open { changes, .. } => changes,
                #[cfg(feature = "guest")]
                Buffer::Every { changes } => changes,
                Buffer::Queued { .. } | Buffer::Closed => Vec::new(),
            })
        }

        /// Runs `run` with the changes to the pins of the engine numbered `engine` made on this thread pushed onto
        /// `queue`, then puts back the buffer this thread had, even when `run` panics.
        pub fn queued<R>(engine: u32, queue: &Queue, run: impl FnOnce() -> R) -> R {
            let queued = Buffer::Queued { engine, queue: Arc::clone(queue) };
            let had = OWN.with(|own| mem::replace(&mut *own.borrow_mut(), queued));
            let _back = PutBack(had);

            run()
        }

        /// The buffer a thread had before it ran a job, put back once the job has run.
        struct PutBack(Buffer);

        impl Drop for PutBack {
            fn drop(&mut self) {
                let had = mem::replace(&mut self.0, Buffer::Closed);
                // A thread being torn down has no buffer left to put back.
                let _ = OWN.try_with(|own| *own.borrow_mut() = had);
            }
        }

        /// Runs `run` with the changes to the pins of blobs of the engine `engine` noted into a buffer of its own, and
        /// answers with what it returned and the changes: for a blocking turn, run on a thread of the host's crew apart
        /// from the steps, whose changes are noted again in the step it lands in (ADR-0072). Whatever buffer the thread
        /// had open is put back after, however `run` ends.
        pub fn apart<R>(engine: u32, run: impl FnOnce() -> R) -> (R, Vec<Change>) {
            let own = Buffer::Open { engine, changes: Vec::new() };
            let had = OWN.with(|buffer| mem::replace(&mut *buffer.borrow_mut(), own));
            let back = PutBack(had);
            let ran = run();
            let changes = OWN.with(|buffer| match mem::replace(&mut *buffer.borrow_mut(), Buffer::Closed) {
                Buffer::Open { changes, .. } => changes,
                #[cfg(feature = "guest")]
                Buffer::Every { changes } => changes,
                Buffer::Queued { .. } | Buffer::Closed => Vec::new(),
            });
            drop(back);

            (ran, changes)
        }

        /// Takes the changes `queue` holds as this begins, adding them to `into`: what is pushed while it takes waits
        /// for the next, so taking is bounded however fast jobs push.
        pub fn take_queued(queue: &Queue, into: &mut Vec<Change>) {
            let ready = queue.len();
            into.extend((0..ready).map_while(|_| queue.pop()));
        }

        /// Takes the changes this thread has made since it last did, adding them to `into`, and keeps its buffer open
        /// for those of every engine: for a guest's library, which hands its changes to its host after each call
        /// (ADR-0014, ADR-0015). Changes made before its buffer was first open went where unbuffered ones go.
        #[cfg(feature = "guest")]
        pub fn take_own(into: &mut Vec<Change>) {
            OWN.with(|own| match &mut *own.borrow_mut() {
                Buffer::Every { changes } => into.append(changes),
                buffer => *buffer = Buffer::Every { changes: Vec::new() },
            });
        }

        /// Takes the changes to the pins of the engine numbered `engine` made where no buffer for it was open, adding
        /// them to `into`.
        pub fn take_shared(engine: u32, into: &mut Vec<Change>) {
            let mut shared = SHARED.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(changes) = shared.get_mut(&engine) {
                into.append(changes);
            }
        }

        /// Forgets the changes left for the engine numbered `engine`, once it has gone.
        pub fn forget(engine: u32) {
            SHARED.lock().unwrap_or_else(PoisonError::into_inner).remove(&engine);
        }
    }
}

#[cfg(all(test, feature = "std"))]
mod tests {
    use super::*;
    use crate::decoded::Refs;
    use crate::{
        Actors, ActorsWriter, Chain, Mail, MailId, PinSource, Pinned, Pinning, SeatNumber, Seated, SenderType, SentAs,
        Unanswered, Written,
    };
    use aethereal_data::{ActorId, DecodeError, Encode, KindId, Writer};
    use alloc::string::String;

    #[test]
    fn bytes_written_keep_their_blobs_and_each_reference_read_back_is_a_pin_of_its_own() {
        // Catches bytes that keep no pin of their own, so the blob is freed once the reference they were written from
        // is dropped; and a reference read back with no pin of its own, freed once the bytes go.
        let id = BlobId::new(7, 3);
        pins::open(7, Vec::new());
        let blob = Bytes::pin(id);
        let Ok(written) = Written::of(&blob) else {
            panic!("a reference is written");
        };
        drop(blob);
        let while_kept: i64 = pins::close().iter().map(|(_, by)| by).sum();
        pins::open(7, Vec::new());
        let read = written.read::<Bytes>(64);
        drop(written);
        let changes = pins::close();

        assert_eq!(while_kept, 1, "the bytes keep the blob");
        assert_eq!(read.as_ref().map(Bytes::id), Ok(id));
        assert_eq!(changes.iter().map(|(_, by)| by).sum::<i64>(), 0, "the reference read back keeps its pin");
    }

    #[test]
    fn text_written_keeps_its_blob_and_reads_back_as_a_pin_of_its_own_on_the_same_blob() {
        // Catches a reference to text whose bytes keep no pin on its blob, and one read back pinning another blob or
        // none, as a reference to bytes is held to.
        pins::open(11, Vec::new());
        let mut puts = Puts::new(11, 1, usize::MAX);
        let Ok(text) = puts.pinned_utf8(&mut String::from("grüße"), Maker::Chassis) else {
            panic!("the text fits");
        };
        let Ok(written) = Written::of(&text) else {
            panic!("a reference to text is written");
        };
        let read = written.read::<Utf8>(64).map(|read| read.id());
        let id = text.id();
        drop((text, written));
        let changes = pins::close();

        assert_eq!(read, Ok(id));
        assert_eq!(puts.stored(id).map(Stored::text), Some("grüße"));
        assert_eq!(changes.iter().map(|(_, by)| by).sum::<i64>(), 0, "every pin taken was let go");
    }

    #[test]
    fn bytes_read_as_text_read_as_their_longest_prefix_that_is_text() {
        // Catches a reference to text a guest forged over a blob of bytes that panics, or reads bytes that are no
        // UTF-8, as a read of text is never refused.
        let stored = Stored::Bytes(Vec::from(*b"ok\xffno"));

        assert_eq!([stored.text(), Stored::checked(Vec::from(*b"fine")).text()], ["ok", "fine"]);
        assert!(matches!(Stored::checked(Vec::from(*b"\xff")), Stored::Bytes(_)));
    }

    #[test]
    fn a_reference_in_bytes_that_keep_no_pin_on_its_blob_is_refused() {
        // Catches a reference read back from bytes that do not keep its blob, which would pin a blob that may have
        // been freed.
        pins::open(8, Vec::new());
        let blob = Bytes::pin(BlobId::new(8, 3));
        let bytes = Written::of(&blob).map(|written| written.bytes().to_vec()).unwrap_or_default();
        let read = Written::new(bytes, Vec::new()).read::<Bytes>(64);
        drop(blob);
        let _ = pins::close();

        assert_eq!(read, Err(DecodeError::Unheld));
    }

    /// `blob` written as mail, and the pins its writer kept beside the bytes, each at where its reference begins.
    fn mailed(blob: &Bytes) -> (Vec<u8>, Vec<Pinning>) {
        let mut held = Vec::new();
        let mut out = Writer::<Actors>::new(ActorsWriter::new(&mut held));
        assert_eq!(blob.encode(&mut out), Ok(()));

        (out.into_bytes(), held)
    }

    /// The reference read out of mail of `bytes` that hold the pins `held` says: as they lie where they were
    /// written, and as a hop's, copied out of the arena they were written in.
    fn read_mailed(bytes: &[u8], held: &[Pinning]) -> [Result<Bytes, DecodeError>; 2] {
        let sender = Seated { id: ActorId::new(1), seat: SeatNumber::new(0) };
        let root = MailId { sender: sender.id, count: 1 };
        let sources = [PinSource::lying(bytes, held), PinSource::copied(bytes, Pinned::lying(held, 0))];

        let (engine, chain) = (SenderType::Stamped(SentAs::Engine), Chain { root, depth: 1 });

        sources.map(|pins| {
            Mail::new(KindId::of::<Unanswered>(), bytes, &pins, sender, engine, chain, 64).contents(Refs::Refused)
        })
    }

    #[test]
    fn a_reference_read_out_of_mail_is_a_copy_of_the_pin_the_mail_holds() {
        // Catches a receiver's reference taken with no pin of its own, freed once the mail's arena is emptied.
        let id = BlobId::new(9, 3);
        pins::open(9, Vec::new());
        let blob = Bytes::pin(id);
        let (bytes, held) = mailed(&blob);
        drop(blob);
        let read = read_mailed(&bytes, &held);
        drop(held);
        let changes = pins::close();

        assert_eq!(read.each_ref().map(|read| read.as_ref().map(Bytes::id)), [Ok(id); 2]);
        assert_eq!(changes.iter().map(|(_, by)| by).sum::<i64>(), 2, "each reference read back keeps its pin");
    }

    #[test]
    fn a_reference_in_mail_with_no_pin_where_it_begins_is_refused() {
        // Catches a reference read out of mail on its bytes alone: mail that holds no pin, one at another place in
        // the bytes, or one on another blob, would each have it pin a blob that may have been freed.
        pins::open(10, Vec::new());
        let (blob, other) = (Bytes::pin(BlobId::new(10, 3)), Bytes::pin(BlobId::new(10, 4)));
        let (bytes, held) = mailed(&blob);
        let elsewhere = [(4, blob.clone())];
        let another = [(0, other.clone())];

        let refused = [read_mailed(&bytes, &[]), read_mailed(&bytes, &elsewhere), read_mailed(&bytes, &another)];

        drop((blob, other, held, elsewhere, another));
        let _ = pins::close();
        assert_eq!(refused.map(|read| read.map(Result::err)), [[Some(DecodeError::Unheld); 2]; 3]);
    }
}
