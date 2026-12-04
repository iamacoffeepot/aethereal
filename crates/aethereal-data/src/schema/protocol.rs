//! The protocol a reference's layout names: its kinds as a set, each by its key beside the key of what it is answered
//! with (ADR-0006, ADR-0016).

use crate::{Boundary, Decode, DecodeError, Encode, EncodeError, KindKey, Plain, Reader, Schema, Shape, Writer};
use alloc::vec::Vec;

/// The most kinds a protocol lists: a tuple of kinds holds at most 64.
pub const MOST_LISTED: usize = 64;

/// One kind of a protocol, by its key, and what it is answered with (ADR-0006, ADR-0016).
///
/// A reference's protocol is a set of these, ascending by kind and each kind once: `&'static [Answered]` in a constant
/// shape, in any order, and a `Vec<Answered>` in a flat schema, in that order. A named kind's key is computed from its
/// name alone, so a kind may hold a reference to a protocol that takes it.
#[derive(Plain, Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Answered {
    /// The kind taken.
    pub kind: KindKey,
    /// What it is answered with.
    pub answer: AnswerKey,
}

/// What a kind of a protocol is answered with: a handler answers with one kind or none (ADR-0059).
///
/// It is written as a key's eight bytes, zero for a kind that is told (ADR-0006).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AnswerKey {
    /// The kind is told: nothing answers it.
    Told,
    /// The kind is answered with the kind of this key.
    Kind(KindKey),
}

impl Answered {
    /// A kind that is told.
    #[must_use]
    pub const fn told(kind: KindKey) -> Self {
        Self { kind, answer: AnswerKey::Told }
    }
}

impl AnswerKey {
    /// The answer whose kinds are `answers`, as a protocol's kinds list them: none, or one.
    ///
    /// # Panics
    ///
    /// When `answers` lists more than one kind: in a constant, the build stops.
    #[must_use]
    pub const fn of(answers: &[KindKey]) -> Self {
        match answers {
            [] => Self::Told,
            [answer] => Self::Kind(*answer),
            [..] => panic!("a kind of a protocol is answered with one kind or none"),
        }
    }

    /// Its bytes as plain data writes them (ADR-0002), for a writer that runs in a constant: a key's, zero for a told
    /// kind.
    #[must_use]
    pub const fn plain_bytes(self) -> [u8; 8] {
        self.key().plain_bytes()
    }

    /// The key it is written as: zero for a told kind.
    pub(crate) const fn key(self) -> KindKey {
        match self {
            Self::Told => KindKey::ZERO,
            Self::Kind(key) => key,
        }
    }
}

impl Schema for AnswerKey {
    const SHAPE: Shape = KindKey::SHAPE;
    const RUST_TYPE: crate::RustType =
        crate::RustType::Named { type_name: crate::TypeName::of::<Self>(), target: None };
}

impl<B: Boundary> Encode<B> for AnswerKey {
    fn encode(&self, out: &mut Writer<'_, B>) -> Result<(), EncodeError> {
        self.key().encode(out)
    }
}

impl<B: Boundary> Decode<B> for AnswerKey {
    fn decode(input: &mut Reader<'_, B>) -> Result<Self, DecodeError> {
        let key = KindKey::decode(input)?;
        let told = key.same(KindKey::ZERO);
        let answer = if told {
            Self::Told
        } else {
            Self::Kind(key)
        };

        Ok(answer)
    }
}

impl Plain for AnswerKey {}

/// A protocol's kinds in the one order a layout reads them in: ascending by kind, each kind once with the answer of its
/// first entry. What a constant writes a protocol as, a layout and a state's section alike.
#[derive(Clone, Copy)]
pub struct ProtocolSet {
    entries: [Answered; MOST_LISTED],
    len: usize,
}

impl ProtocolSet {
    /// The set of `entries`.
    ///
    /// # Panics
    ///
    /// When `entries` lists more than 64 distinct kinds: in a constant, the build stops.
    #[must_use]
    pub const fn of(entries: &[Answered]) -> Self {
        let mut set = Self { entries: [Answered::told(KindKey::ZERO); MOST_LISTED], len: 0 };
        let mut index = 0;
        while index < entries.len() {
            set.insert(entries[index]);
            index += 1;
        }

        set
    }

    /// Adds `entry` in its place, unless its kind is held: a kind listed twice keeps the answer of its first entry.
    const fn insert(&mut self, entry: Answered) {
        let mut at = 0;
        while at < self.len && self.entries[at].kind.bits() < entry.kind.bits() {
            at += 1;
        }
        let held = at < self.len && self.entries[at].kind.same(entry.kind);
        if held {
            return;
        }

        assert!(self.len < MOST_LISTED, "a protocol lists at most 64 kinds");
        let mut index = self.len;
        while index > at {
            self.entries[index] = self.entries[index - 1];
            index -= 1;
        }
        self.entries[at] = entry;
        self.len += 1;
    }

    /// The entries, ascending by kind.
    #[must_use]
    pub const fn entries(&self) -> &[Answered] {
        self.entries.split_at(self.len).0
    }

    /// Whether `other` holds the same kinds, each answered alike.
    #[must_use]
    pub const fn same(&self, other: &Self) -> bool {
        let ours = self.entries();
        let theirs = other.entries();
        if ours.len() != theirs.len() {
            return false;
        }

        let mut index = 0;
        while index < ours.len() {
            let kinds_alike = ours[index].kind.same(theirs[index].kind);
            let answers_alike = ours[index].answer.key().same(theirs[index].answer.key());
            let alike = kinds_alike && answers_alike;
            if !alike {
                return false;
            }
            index += 1;
        }

        true
    }
}

/// The flat form of a constant protocol: ascending by kind, each kind once with the answer of its first entry.
pub(super) fn protocol_node(entries: &[Answered]) -> Vec<Answered> {
    let mut flat = entries.to_vec();
    // A stable sort, so a kind listed twice keeps the answer of its first entry.
    flat.sort_by_key(|entry| entry.kind);
    flat.dedup_by_key(|entry| entry.kind);

    flat
}

/// Whether a flat protocol's kinds are ascending, each once: the one order a flat schema holds them in.
pub(super) fn is_ascending(entries: &[Answered]) -> bool {
    entries.windows(2).all(|pair| matches!(pair, [first, second] if first.kind < second.kind))
}
