//! What a running guest is relied on for: each kind a reference to it was proven for, what that proof allows it to be
//! answered with, and who proved it (ADR-0016, ADR-0054).
//!
//! A proof made at run time, a cast or a guard proving a sender, asks for what it relies on as effects,
//! [`What::Relied`](crate::What::Relied) for each kind and [`What::ReliedFor`](crate::What::ReliedFor) for the protocol
//! as a whole, when the guest it proves was not already relied on for the protocol by the proof's code as the step
//! began, as a table finds through [`Table::proving`](crate::Table::proving) or [`Table::rely`](crate::Table::rely), as a spawn by name
//! will (ADR-0059). A proof made at build time relies on nothing. The engine keeps each live guest's reliances beside
//! its entry in the table, and they only grow while it runs.
//!
//! A guest keeps both: each kind, which a move checks its new code against, and each protocol with its prover, which a
//! proof of the same protocol by the same code checks first. A guest moves only onto code that keeps every reliance,
//! and a proof reads the guest's type and its reliances as the step began, so a guest relied on for a protocol by a
//! prover lists the protocol's kinds: a proof that finds it so reads nothing more.

use crate::BlobId;
use crate::effect::{Effect, What};
use crate::seat::Seated;
use aethereal_data::{ActorId, Budget, Fnv, KindId, from_bytes};
use alloc::vec::Vec;

/// One kind a protocol takes, and what a reference proven for it allows that kind to be answered with: what a proof
/// relies on its target for, as the protocol names it, fixed when the program is built (ADR-0016).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Relying {
    pub kind: KindId,
    pub answer: AnsweredWith,
}

/// What a proof allows a kind to be answered with: a handler answers with one kind or none (ADR-0059).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnsweredWith {
    /// Nothing: the kind is told, as every kind of a tuple of kinds is.
    Nothing,
    /// The kind of this id.
    Kind(KindId),
}

/// Who proved a reference: whose code holds it, and moves with it (ADR-0054).
///
/// A module is named by its blob's id written out in its two parts, so the case's tag lies in the padding between
/// them, a prover takes sixteen bytes, and an effect that asks for a reliance is no wider than the widest other.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Prover {
    /// The program's own code, a native actor's, which moves only with a rebuild.
    Program,
    /// A guest's module: the blob of its code, the one [`BlobId::new`] makes of `engine` and `bits`.
    Module { engine: u32, bits: u64 },
}

/// One thing a guest is relied on for: a kind a reference to it was proven for, an answer the proof allows, and who
/// proved it (ADR-0054). A kind proven again by the same prover with another answer is a second reliance beside the
/// first, so the two together keep the answers both proofs allow.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reliance {
    pub kind: KindId,
    pub answer: AnsweredWith,
    pub prover: Prover,
}

/// A protocol, by one id: the FNV-1a hash of each of its kinds and what that kind is answered with, written one after
/// another as [`Relying::to_bytes`] writes them (ADR-0006, ADR-0054). Protocols that list the same kinds, in the same
/// order, answered alike, have one id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ProtocolId(u64);

/// A protocol a guest is relied on for as a whole, and who proved it: what a proof of the same protocol by the same
/// code finds held, beside each kind the protocol takes (ADR-0054).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ReliedFor {
    pub protocol: ProtocolId,
    pub prover: Prover,
}

/// What a proof of a protocol reads of it, fixed when the program is built: its id, its kinds, and what each is
/// answered with (ADR-0016, ADR-0054). Each [`Listed`](crate::Listed) protocol holds its own as a constant.
#[derive(Debug)]
pub struct Proving {
    id: ProtocolId,
    kinds: &'static [KindId],
    relying: &'static [Relying],
}

/// One thing a proof asks that a guest be relied on for (ADR-0054).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReliedOn {
    /// A kind, what the proof allows it to be answered with, and who proved it: what a move checks.
    Kind(Reliance),
    /// The protocol as a whole, and who proved it: what a proof of it again by the same code checks first.
    Protocol(ReliedFor),
}

/// What one live guest is relied on for, each reliance once, in one order whatever order they were folded in, so the
/// same turns always leave the same reliances (ADR-0011).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Reliances {
    /// Each reliance, ordered by kind, then prover, then answer.
    held: Vec<Reliance>,
    /// Each protocol the guest is relied on for, with who proved it, ordered by protocol, then prover. A protocol is
    /// held only beside every reliance on its kinds by the same prover.
    protocols: Vec<ReliedFor>,
}

/// What a table holds of the actor a proof relies on, as the step began (ADR-0054). It is one word, so a table hands it
/// back beside the actor's type in two registers.
#[derive(Debug, Clone, Copy)]
pub enum Relied<'t> {
    /// A native actor: its code is the program's own and never moves, so a proof of it relies on nothing.
    Native,
    /// A live guest, relied on for these; or, relied on for nothing, [`Relied::unheld`], an actor the table did not
    /// hold as the step began, stood up since or ended, which a proof asks for everything of, and the fold keeps only
    /// for a live guest.
    Guest(&'t Reliances),
}

/// Nothing relied on: what an actor the table did not hold as the step began is relied on for.
static NONE: Reliances = Reliances { held: Vec::new(), protocols: Vec::new() };

impl Relying {
    /// How many bytes [`Self::to_bytes`] writes.
    pub const BYTES: usize = 17;

    /// How many bytes the most a protocol lists, 64 kinds, take written one after another: what a guest writes a
    /// proof's into on its stack, for its host to read.
    pub const ROOM: usize = 64 * Self::BYTES;

    /// Writes each of `relying` into `room`, one after another as [`Self::to_bytes`] writes it, as many as it has room
    /// for: answers with how many bytes they take.
    pub fn write_all(relying: &[Self], room: &mut [u8; Self::ROOM]) -> usize {
        let mut len = 0;
        for (slot, relying) in room.chunks_exact_mut(Self::BYTES).zip(relying) {
            slot.copy_from_slice(&relying.to_bytes());
            len += Self::BYTES;
        }

        len
    }

    /// Each one `written` holds, one after another as [`Self::to_bytes`] writes them, read where they lie: none when
    /// one does not read back, or bytes are left over.
    #[must_use]
    pub fn read_all(written: &[u8]) -> Option<impl Iterator<Item = Self> + Clone + '_> {
        let chunks = written.chunks_exact(Self::BYTES);
        let is_whole = chunks.remainder().is_empty();
        let reads = is_whole && chunks.clone().all(|chunk| Self::read(chunk).is_some());

        reads.then(|| chunks.filter_map(Self::read))
    }

    /// A kind told, as every kind of a tuple of kinds is.
    #[must_use]
    pub const fn told(kind: KindId) -> Self {
        Self { kind, answer: AnsweredWith::Nothing }
    }

    /// The kind `kind`, answered with the one kind of `answers`, or with nothing when it holds none, as a named
    /// protocol's `Carries` lists them.
    ///
    /// # Panics
    ///
    /// When `answers` holds more than one kind, which a handler cannot answer with: in a constant, the build stops.
    #[must_use]
    pub const fn answered(kind: KindId, answers: &[KindId]) -> Self {
        let answer = match answers {
            [] => AnsweredWith::Nothing,
            [answer] => AnsweredWith::Kind(*answer),
            [..] => panic!("a kind of a protocol is answered with one kind or none"),
        };

        Self { kind, answer }
    }

    /// The reliance it is, proven by `prover`.
    #[must_use]
    pub const fn by(self, prover: Prover) -> Reliance {
        Reliance { kind: self.kind, answer: self.answer, prover }
    }

    /// Its bytes, as a guest hands them to its host: the kind's id, a byte that is one when it is answered, and the
    /// answer's id, or eight zeros for none.
    #[must_use]
    pub const fn to_bytes(self) -> [u8; Self::BYTES] {
        let mut bytes = [0u8; Self::BYTES];
        let kind = self.kind.plain_bytes();
        let mut index = 0;
        while index < 8 {
            bytes[index] = kind[index];
            index += 1;
        }
        if let AnsweredWith::Kind(answer) = self.answer {
            bytes[8] = 1;
            let answer = answer.plain_bytes();
            let mut index = 0;
            while index < 8 {
                bytes[9 + index] = answer[index];
                index += 1;
            }
        }

        bytes
    }

    /// It, from what [`Self::to_bytes`] wrote: none when they do not read back.
    #[must_use]
    pub fn read(bytes: &[u8]) -> Option<Self> {
        let kind = kind_at(bytes.get(..8)?)?;
        let answer = match bytes.get(8)? {
            0 => AnsweredWith::Nothing,
            1 => AnsweredWith::Kind(kind_at(bytes.get(9..Self::BYTES)?)?),
            _ => return None,
        };

        Some(Self { kind, answer })
    }
}

/// The 64 bits of `kind`, as its plain bytes hold them: what reliances are ordered by.
const fn bits(kind: KindId) -> u64 {
    u64::from_le_bytes(kind.plain_bytes())
}

/// The id whose plain bytes are `bytes`: none when they do not read as one.
fn kind_at(bytes: &[u8]) -> Option<KindId> {
    from_bytes::<KindId>(bytes, &mut Budget::new(8)).ok()
}

impl Prover {
    /// The guest's module whose code is the blob `blob`.
    #[must_use]
    pub const fn module(blob: BlobId) -> Self {
        Self::Module { engine: blob.engine(), bits: blob.bits() }
    }
}

impl ProtocolId {
    /// The id of the protocol whose kinds, and what each is answered with, are `relying`, in order.
    #[must_use]
    pub const fn of(relying: &[Relying]) -> Self {
        let mut hash = Fnv::new();
        let mut index = 0;
        while index < relying.len() {
            hash = hash.bytes(&relying[index].to_bytes());
            index += 1;
        }

        Self(hash.finish())
    }

    /// The id of the protocol whose kinds `written` holds, written one after another as [`Relying::to_bytes`] writes
    /// them: what a guest's host finds a guest's proof's protocol by, from what the guest wrote, without reading it.
    #[must_use]
    pub const fn written(written: &[u8]) -> Self {
        Self(Fnv::new().bytes(written).finish())
    }
}

impl Proving {
    /// What a proof of the protocol whose kinds are `kinds`, each answered as `relying` says in the same order, reads.
    #[must_use]
    pub const fn new(kinds: &'static [KindId], relying: &'static [Relying]) -> Self {
        Self { id: ProtocolId::of(relying), kinds, relying }
    }

    /// The protocol's kinds, in order: what a cast checks its target's type lists (ADR-0016).
    #[must_use]
    pub const fn kinds(&self) -> &'static [KindId] {
        self.kinds
    }

    /// Each of the protocol's kinds, with what a reference proven for it allows that kind to be answered with.
    #[must_use]
    pub const fn relying(&self) -> &'static [Relying] {
        self.relying
    }

    /// The protocol as a whole, proven by `prover`.
    #[must_use]
    pub const fn by(&self, prover: Prover) -> ReliedFor {
        ReliedFor { protocol: self.id, prover }
    }
}

impl Reliance {
    /// What it is ordered by among a guest's reliances: its kind, its prover, and its answer, none first.
    fn order(&self) -> (u64, Prover, u64, bool) {
        let (answer, is_answered) = match self.answer {
            AnsweredWith::Nothing => (0, false),
            AnsweredWith::Kind(answer) => (bits(answer), true),
        };

        (bits(self.kind), self.prover, answer, is_answered)
    }
}

impl ReliedOn {
    /// The effect by which the actor `by` asks that the guest `on` stands for be relied on for it.
    #[must_use]
    pub const fn asked(self, by: Seated, on: ActorId) -> Effect {
        let what = match self {
            Self::Kind(reliance) => What::Relied { on, reliance },
            Self::Protocol(relied_for) => What::ReliedFor { on, relied_for },
        };

        Effect::new(by, what)
    }
}

impl Reliances {
    /// Whether it holds `reliance`.
    #[must_use]
    pub fn holds(&self, reliance: &Reliance) -> bool {
        self.held.binary_search_by_key(&reliance.order(), Reliance::order).is_ok()
    }

    /// Whether the guest is relied on for the protocol `proving` reads, by `prover`: then it lists every kind of it.
    #[inline]
    #[must_use]
    pub fn proven(&self, proving: &Proving, prover: Prover) -> bool {
        self.relies_for(proving.by(prover))
    }

    /// Whether the guest is relied on for `relied_for`'s protocol by its prover.
    #[inline]
    #[must_use]
    pub fn relies_for(&self, relied_for: ReliedFor) -> bool {
        self.protocols.binary_search(&relied_for).is_ok()
    }

    /// Adds what `relied_on` asks for, when it does not hold it already.
    pub fn add(&mut self, relied_on: ReliedOn) {
        match relied_on {
            ReliedOn::Kind(reliance) => {
                if let Err(at) = self.held.binary_search_by_key(&reliance.order(), Reliance::order) {
                    self.held.insert(at, reliance);
                }
            }
            ReliedOn::Protocol(relied_for) => {
                if let Err(at) = self.protocols.binary_search(&relied_for) {
                    self.protocols.insert(at, relied_for);
                }
            }
        }
    }

    /// Each reliance, ordered by kind, then prover, then answer.
    #[must_use]
    pub fn all(&self) -> &[Reliance] {
        &self.held
    }

    /// Each protocol the guest is relied on for, with who proved it, ordered by protocol, then prover.
    #[must_use]
    pub fn protocols(&self) -> &[ReliedFor] {
        &self.protocols
    }
}

impl Relied<'_> {
    /// What an actor the table did not hold as the step began, stood up since or ended, is relied on for: nothing, so a
    /// proof of it asks for everything.
    #[must_use]
    pub fn unheld() -> Self {
        Self::Guest(&NONE)
    }

    /// Asks, into `effects`, as the turn of `by`, whose code `prover` names, for what the actor `on` stands for was not
    /// relied on for, as the step began, of the protocol `proving` reads, which the turn proved of it itself: a cast
    /// of an actor whose type the turn holds, or a guard proving a sender from its stamp (ADR-0054).
    #[inline]
    pub fn rely(self, (by, prover): (Seated, Prover), on: ActorId, proving: &Proving, effects: &mut Vec<Effect>) {
        match self {
            Self::Native => {}
            Self::Guest(reliances) if reliances.proven(proving, prover) => {}
            Self::Guest(_) => self.ask((by, prover), on, proving, effects),
        }
    }

    /// Each reliance a proof of the protocol `relied_for` names, by its prover, whose kinds and their answers are
    /// `relying`, asks for: none of a native actor, nor of a guest relied on for the protocol by the prover already;
    /// otherwise each kind the actor is not relied on for by the prover yet, then the protocol as a whole.
    pub fn lacking(
        self,
        relied_for: ReliedFor,
        relying: impl Iterator<Item = Relying>,
    ) -> impl Iterator<Item = ReliedOn> {
        let asks = match self {
            Self::Native => false,
            Self::Guest(reliances) => !reliances.relies_for(relied_for),
        };
        let kinds = asks.then_some(relying).into_iter().flatten();
        let lacking =
            kinds.map(move |relying| relying.by(relied_for.prover)).filter(move |reliance| !self.covers(reliance));

        lacking.map(ReliedOn::Kind).chain(asks.then_some(ReliedOn::Protocol(relied_for)))
    }

    /// Asks, into `effects`, as the turn of `by`, for what [`Self::lacking`] finds a proof of `proving` by `prover`
    /// lacks of the actor `on` stands for: kept out of line, as a proof that relies on a guest for something new is rare
    /// beside one that finds it relied on.
    #[cold]
    #[inline(never)]
    pub fn ask(self, (by, prover): (Seated, Prover), on: ActorId, proving: &Proving, effects: &mut Vec<Effect>) {
        let lacking = self.lacking(proving.by(prover), proving.relying.iter().copied());

        effects.extend(lacking.map(|relied_on| relied_on.asked(by, on)));
    }

    /// Whether a proof need not ask for `reliance`: of a native actor, or of a guest that holds it.
    fn covers(self, reliance: &Reliance) -> bool {
        match self {
            Self::Native => true,
            Self::Guest(reliances) => reliances.holds(reliance),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Start, Stop, Tick};

    /// Two kinds of a protocol, one told and one answered, as a named protocol's `Carries` lists them.
    fn relying() -> [Relying; 2] {
        let (told, asked, answer) = (KindId::of::<Tick>(), KindId::of::<Start>(), KindId::of::<Stop>());

        [Relying::told(told), Relying::answered(asked, &[answer])]
    }

    #[test]
    fn a_protocols_id_is_the_same_from_its_constant_and_from_what_a_guest_wrote() {
        // Catches the host finding a guest's proof by another id than the same proof made by native code, which would
        // ask again for a protocol already relied on, or find held one that is not.
        let relying = relying();
        let mut room = [0u8; Relying::ROOM];
        let len = Relying::write_all(&relying, &mut room);

        assert_eq!(ProtocolId::of(&relying), ProtocolId::written(&room[..len]));
    }
}
