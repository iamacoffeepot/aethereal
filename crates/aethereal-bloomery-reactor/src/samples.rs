//! Kinds, views, reactors, and values the tests share.

use crate::{
    AnyRequest, Artifact, Event, MovesHead, OnFold, OnReaction, Queries, Reactor, ReactorEnv, ReactorName, View,
    ViewEnv, ViewName, dispatch_fold, dispatch_reaction,
};
use aethereal_bloomery_journal::{Batch, Cause, Citations, Entry, Journaled, Ref, Seq};
use aethereal_bloomery_program::{FaultError, decode};
use aethereal_data::{Decode, Encode, Kind, KindId, Migrate, Plain, Writer, text, to_bytes};
use alloc::vec;
use alloc::vec::Vec;

/// A note: one number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "test.reactor.note")]
pub struct Note {
    pub text: u32,
}

/// A list of notes, citing each.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "test.reactor.notes")]
pub struct Notes {
    pub notes: Vec<Ref<Note>>,
}

/// An event posting a list of notes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "test.reactor.posted")]
pub struct Posted {
    pub notes: Ref<Notes>,
}

/// What [`Tally`] is asked: its totals.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.reactor.totals")]
pub struct Totals;

/// What [`Tally`] answers: the sum of every note posted, and how many posts it folded.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "test.reactor.totaled")]
pub struct Totaled {
    pub total: u32,
    pub posts: u32,
}

/// Sums the notes of each post, reading its list, then the notes on it in one round; a note of nothing fails it.
#[derive(Default)]
pub struct Tally {
    totaled: Totaled,
}

impl View for Tally {
    const NAME: ViewName = ViewName::new("tally");
    const DOC: &'static str = "Sums every note posted.";

    type Subscribes = (Event<Posted>,);
    type Query = Totals;
    type Answer = Totaled;

    async fn fold(&mut self, entry: &Entry, env: &mut ViewEnv) -> Result<(), FaultError> {
        dispatch_fold(self, entry, env).await
    }

    fn query(&self, _: &Totals) -> Result<Totaled, FaultError> {
        Ok(self.totaled)
    }
}

impl OnFold<Event<Posted>> for Tally {
    async fn on(&mut self, _: &Entry, posted: Posted, env: &mut ViewEnv) -> Result<(), FaultError> {
        let notes = env.read(posted.notes).await?;
        for read in env.read_all(&notes.notes).await {
            let note = read?;
            if note.text == 0 {
                return Err(FaultError::new(text!("a note of nothing")));
            }
            self.totaled.total = self.totaled.total.saturating_add(note.text);
        }
        self.totaled.posts += 1;

        Ok(())
    }
}

/// On each post, reads its list, asks [`Tally`] its totals, and posts a note of the total: a list it stages, citing a
/// note it stages, and the post of it.
#[derive(Default)]
pub struct Echo;

impl Reactor for Echo {
    const NAME: ReactorName = ReactorName::new("echo");
    const DOC: &'static str = "Posts the total of every note so far.";

    type Subscribes = (Event<Posted>,);
    type Reads = (Tally,);
    type Emits = (Event<Posted>,);
    type Config = ();

    async fn react(&self, entry: &Entry, env: &mut ReactorEnv<Self::Reads, Self::Emits>) -> Result<(), FaultError> {
        dispatch_reaction(self, entry, env).await
    }
}

impl OnReaction<Event<Posted>> for Echo {
    async fn on(
        &self,
        _: &Entry,
        posted: Posted,
        env: &mut ReactorEnv<Self::Reads, Self::Emits>,
    ) -> Result<(), FaultError> {
        let notes = env.read(posted.notes).await?;
        let totaled = env.query::<Tally>(&Totals).await?;
        let note = env.stage(&Note { text: totaled.total })?;
        let echoed = env.stage(&Notes { notes: [notes.notes, vec![note]].concat() })?;

        Ok(env.emit(&Posted { notes: echoed })?)
    }
}

/// Subscribes to produced [`Note`] artifacts, uses a [`Note`] static config, and declares multiple emission variants
/// (used in manifest & section round-trip tests).
#[derive(Default)]
pub struct Configured;

impl Reactor for Configured {
    const NAME: ReactorName = ReactorName::new("configured");
    const DOC: &'static str = "Reacts to produced notes with a static note config.";

    type Subscribes = (Artifact<Note>,);
    type Reads = ();
    type Emits = (Event<Note>, AnyRequest, MovesHead<Note>);
    type Config = Note;

    async fn react(
        &self,
        entry: &Entry,
        env: &mut ReactorEnv<Self::Reads, Self::Emits, Self::Config>,
    ) -> Result<(), FaultError> {
        dispatch_reaction(self, entry, env).await
    }
}

impl OnReaction<Artifact<Note>> for Configured {
    async fn on(
        &self,
        _: &Entry,
        note: Ref<Note>,
        env: &mut ReactorEnv<Self::Reads, Self::Emits, Self::Config>,
    ) -> Result<(), FaultError> {
        let note = env.read(note).await?;
        let bias = env.config().text;
        Ok(env.emit(&Note { text: note.text.saturating_add(bias) })?)
    }
}

/// The `K` `entry` holds, as a view or a reactor reads its own entry.
pub fn decoded<K: Kind + Decode<Journaled>>(entry: &Entry) -> Result<K, FaultError> {
    decode(&entry.payload).map_err(|error| FaultError::new(text!("{error}")))
}

/// The plain bytes of `value`.
pub fn plain<T: Plain>(value: &T) -> Vec<u8> {
    let Ok(bytes) = to_bytes(value) else {
        panic!("a sample encodes");
    };
    bytes
}

/// The reference to a `value` as a batch stages it.
pub fn staged<K: Kind + Encode<Journaled>>(value: &K) -> Ref<K> {
    let Ok(reference) = Batch::new().stage(value) else {
        panic!("a sample stages");
    };
    reference
}

/// The entry at `seq` of `event`, caused by `cause`, as the journal records it.
pub fn entry<K: Kind + Encode<Journaled>>(seq: u64, event: &K, cause: Cause) -> Entry {
    let mut citations = Vec::new();
    let mut out = Writer::<Journaled>::new(Citations::new(&mut citations));
    assert_eq!(event.encode(&mut out), Ok(()));
    Entry {
        seq: Seq::new(seq),
        kind_key: K::KEY,
        kind_id: KindId::of::<K>(),
        cause,
        recorded_at_millis: 0,
        payload: out.into_bytes(),
        citations,
    }
}

/// `value` in unsigned LEB128, in the 5 bytes a `u32` of any size fits: the tests' own writer of what a module's
/// reader reads.
fn leb(value: u32) -> Vec<u8> {
    (0..5)
        .map(|group| {
            let low = u8::try_from((value >> (7 * group)) & 0x7f).unwrap_or(0);
            let more = if group < 4 {
                0x80
            } else {
                0
            };
            low | more
        })
        .collect()
}

/// A module of version 1 whose one section is the custom section `name` holding `payload`.
pub fn module(name: &str, payload: &[u8]) -> Vec<u8> {
    let length = u32::try_from(name.len()).unwrap_or(u32::MAX);
    let contents = [leb(length), name.as_bytes().to_vec(), payload.to_vec()].concat();
    let size = u32::try_from(contents.len()).unwrap_or(u32::MAX);
    [b"\0asm\x01\0\0\0".to_vec(), vec![0], leb(size), contents].concat()
}
