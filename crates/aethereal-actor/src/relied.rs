//! What a running guest is relied on for, and who relies on it: each kind a reference to it was proven for, what that
//! proof allows the kind to be answered with, and how many live actors hold such a proof (ADR-0016, ADR-0054).
//!
//! Every proof made at run time, a cast, a guard proving a sender, or a spawn by name, relies on its target, when the
//! target is a guest, for each kind of its protocol with the answer the protocol carries for it, and the actor that
//! made the proof holds the reliance. The holder keeps what it holds beside it in its seat, a [`HolderSet`]: a proof
//! it made before finds itself there and writes nothing, and a new one adds to the set and asks
//! [`What::Relied`](crate::What::Relied), which the table folds under the target's id as one more holder. A holder's
//! end asks [`What::Unrelied`](crate::What::Unrelied) for each reliance it holds, folded alike as one fewer, so a
//! reliance whose last holder ended is released. A native target never moves, so a proof of one relies on nothing.
//!
//! A guest that ends lets go of what it is relied on for with its entry, and what each holder holds of it is dropped
//! as the holder's set grows: once the set has doubled since it was last pruned, the holder's turn that adds to it
//! drops each entry whose guest has ended, and asks [`What::Unholding`](crate::What::Unholding) for each such guest,
//! so the table's copy drops them too.

use crate::effect::{Effect, What};
use crate::{BlobId, Declared, DeclaredRef, SeatNumber, Seated};
use aethereal_data::{ActorId, ActorPath, Budget, Fnv, KindId, KindKey, Plain, from_bytes};
use alloc::boxed::Box;
use alloc::vec::Vec;
use core::mem::MaybeUninit;
use core::{fmt, ptr};

/// One kind a protocol takes, and what a reference proven for it allows that kind to be answered with: what a proof
/// relies on its target for, a reliance, as the protocol names it, fixed when the program is built (ADR-0016).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Relying {
    pub kind: KindId,
    pub answer: AnsweredWith,
}

/// What a proof allows a kind to be answered with: a handler answers with one kind or none (ADR-0059).
///
/// Held as one id, so a cast compares a handler's answer with the one its protocol allows as two words: nothing is
/// the id of `AnswersNothing`, a kind no handler answers with and no actor sends, so no answer of a kind shares it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AnsweredWith(KindId);

/// The kind whose id [`AnsweredWith`] holds for nothing: never sent, and never answered with, as no code outside this
/// module names it, and a guest's proof that names it as an answer does not read.
#[derive(Plain)]
#[kind(name = "aether.actor.answers_nothing")]
struct AnswersNothing;

/// One thing a live guest is relied on for, and how many live actors hold a proof that relies on it for it
/// (ADR-0054).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reliance {
    pub relying: Relying,
    /// How many live holders hold it: at least one, as a reliance whose last holder ended is released.
    pub holders: u32,
}

/// A protocol, by one id: the FNV-1a hash of each of its kinds and what that kind is answered with, written one after
/// another as [`Relying::to_bytes`] writes them (ADR-0006, ADR-0054). Protocols that list the same kinds, in the same
/// order, answered alike, have one id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ProtocolId(u64);

/// What a proof of a protocol reads of it, fixed when the program is built: its id, and its kinds, each with what it
/// is answered with (ADR-0016, ADR-0054). Each [`Listed`](crate::Listed) protocol holds its own as a constant.
#[derive(Debug)]
pub struct Proving {
    id: ProtocolId,
    relying: &'static [Relying],
}

/// What the proof of a reference finds of the actor it refers to, as a host answers a guest that asks it to prove one
/// (ADR-0016, ADR-0054).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Proof {
    /// It is live, and its type keeps every kind of the protocol, with the answer the protocol carries for it: the
    /// proof's holder relies on it for the protocol.
    Kept,
    /// It is live, and its type does not.
    Unkept,
    /// It has ended, as the table stood when the step began.
    Ended,
}

impl Proof {
    /// The number a host answers a guest with for it: one for [`Self::Kept`], two for [`Self::Ended`], and nought for
    /// [`Self::Unkept`].
    #[must_use]
    pub const fn code(self) -> u32 {
        match self {
            Self::Unkept => 0,
            Self::Kept => 1,
            Self::Ended => 2,
        }
    }

    /// The proof `code` stands for, as [`Self::code`] writes it: a number it writes for none is unkept, as an answer
    /// that does not read proves nothing.
    #[must_use]
    pub const fn of_code(code: u32) -> Self {
        match code {
            1 => Self::Kept,
            2 => Self::Ended,
            _ => Self::Unkept,
        }
    }

    /// Whether the actor is live and its type keeps the protocol: what a cast answers with a reference.
    #[must_use]
    pub const fn is_kept(self) -> bool {
        matches!(self, Self::Kept)
    }
}

/// What one live guest is relied on for, each reliance once with the count of its holders, in one order whatever
/// order they were folded in, so the same turns always leave the same reliances (ADR-0011).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Reliances {
    /// Each reliance, ordered by kind, then answer.
    held: Vec<Reliance>,
}

/// What a table keeps of what an actor is relied on for, beside its type (ADR-0054). A guest's reliances are boxed
/// apart from its entry, so the entry every proof reads stays small.
#[derive(Debug, Default)]
pub enum Relies {
    /// Nothing: a native actor, which no proof relies on; or an actor that has ended, kept only to name it.
    #[default]
    Nothing,
    /// What a live guest is relied on for: empty as it is made.
    On(Box<Reliances>),
}

/// What a table holds of what an actor is relied on for (ADR-0054).
#[derive(Clone, Copy)]
pub enum Relied<'t> {
    /// A native actor: its code is the program's own and never moves, so a proof of it relies on nothing.
    Native,
    /// A guest, relied on for `reliances`; or, relied on for nothing, [`Relied::unheld`], an actor the table does not
    /// hold.
    Guest { reliances: &'t Reliances },
}

/// A live guest as a table held it when the step began: what a publish's group is checked against, as each guest of a
/// kind the group makes moves with it (ADR-0054).
#[derive(Clone, Copy)]
pub struct LiveGuest<'t> {
    pub id: ActorId,
    /// The seat it sits in.
    pub seat: SeatNumber,
    /// What the type of the code it runs declares: the type the group replaces.
    pub declared: &'t DeclaredRef,
    /// The blob of the code it runs: it is behind its kind's head when that is another blob.
    pub blob: BlobId,
    /// What it is relied on for, each reliance with how many live holders hold it.
    pub reliances: &'t Reliances,
    /// What it relies on each guest for, as the table's copy of its holder set holds it.
    pub holding: &'t [(ActorId, Relying)],
}

/// A reliance a guest's new code would not keep, and who holds it (ADR-0054).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unkept {
    pub relying: Relying,
    pub by: HeldBy,
}

/// Who holds a reliance, as a table names it as the step began (ADR-0054).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HeldBy {
    /// The live actor at this path.
    Actor(ActorPath),
    /// An actor that has ended, whose release of it is still to be folded.
    Ended,
}

/// What an actor holds of what it proved: each guest it relies on and what for, and each protocol it proved of a
/// guest, with the type it read (ADR-0054). Kept beside the actor in its seat and written by its own turns, so a proof
/// it made before, in an earlier step or an earlier turn of this one, finds itself here and asks for nothing.
#[derive(Debug, Default)]
pub struct HolderSet {
    /// Each guest it relies on, with what for, ordered by the guest's id, then the reliance.
    held: Vec<(ActorId, Relying)>,
    /// Each protocol it proved of a guest, with the type of the guest's it read, ordered by the guest's id, then the
    /// protocol: each kind of it is in `held`, so a proof of it again, of the guest while it runs that code, reads
    /// nothing more.
    proven: Vec<Proven>,
    /// How many reliances `held` kept when it last dropped those on guests that had ended: it drops them again once
    /// it holds twice as many, so a holder of many guests that end in turn holds a bounded set, and drops each entry
    /// once, at a constant cost for each it added.
    kept: usize,
}

/// A protocol proven of a guest, and the type of the guest's the proof read.
#[derive(Debug, Clone)]
struct Proven {
    on: u64,
    protocol: ProtocolId,
    read: DeclaredRef,
}

/// What a turn reaches of what its actor holds of its proofs: the set the engine keeps for it, or, in a guest's code,
/// none, as its host keeps it (ADR-0015, ADR-0054).
pub enum Reliant<'a> {
    /// The set the engine keeps for the actor.
    Here(&'a mut HolderSet),
    /// A guest's, which its host keeps and writes as it checks each proof.
    Hosted,
}

impl AnsweredWith {
    /// Nothing: the kind is told, as every kind of a tuple of kinds is.
    pub const NOTHING: Self = Self(KindId::of::<AnswersNothing>());

    /// The kind of the id `answer`.
    #[must_use]
    pub const fn kind(answer: KindId) -> Self {
        Self(answer)
    }

    /// The one kind of `answers`, or nothing when it holds none, as a handler's answers or a named protocol's
    /// `Carries` list them.
    ///
    /// # Panics
    ///
    /// When `answers` holds more than one kind, which a handler cannot answer with: in a constant, the build stops.
    #[must_use]
    pub const fn of(answers: &[KindId]) -> Self {
        match answers {
            [] => Self::NOTHING,
            [answer] => Self::kind(*answer),
            [..] => panic!("a kind is answered with one kind or none"),
        }
    }

    /// Whether it is nothing: the kind is told.
    #[must_use]
    pub const fn is_nothing(self) -> bool {
        self.0.same(Self::NOTHING.0)
    }

    /// The id of the kind it answers with: none when it answers with nothing.
    #[must_use]
    pub const fn id(self) -> Option<KindId> {
        if self.is_nothing() {
            None
        } else {
            Some(self.0)
        }
    }

    /// The kind of the id `answer`, as a guest's proof names it: none when it is the id held for nothing, which no
    /// kind is answered with.
    #[must_use]
    pub const fn named(answer: KindId) -> Option<Self> {
        let answered = Self(answer);
        if answered.is_nothing() {
            None
        } else {
            Some(answered)
        }
    }
}

/// Nothing relied on: what an actor the table does not hold is relied on for.
static NONE: Reliances = Reliances { held: Vec::new() };

impl Relying {
    /// How many bytes [`Self::to_bytes`] writes.
    pub const BYTES: usize = 17;

    /// How many bytes the most a protocol lists, 64 kinds, take written one after another: what a guest writes a
    /// proof's into on its stack, for its host to read.
    pub const ROOM: usize = 64 * Self::BYTES;

    /// Writes each of `relying` into `room`, one after another as [`Self::to_bytes`] writes it, as many as it has room
    /// for: answers with how many bytes they take. The rest of `room` is left unwritten, so a guest's proof writes only
    /// what its host reads, and does not first clear the room for the most a protocol lists.
    pub fn write_all(relying: &[Self], room: &mut [MaybeUninit<u8>; Self::ROOM]) -> usize {
        let mut len = 0;
        for (slot, relying) in room.chunks_exact_mut(Self::BYTES).zip(relying) {
            for (byte, written) in slot.iter_mut().zip(relying.to_bytes()) {
                byte.write(written);
            }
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
        Self { kind, answer: AnsweredWith::NOTHING }
    }

    /// The kind `kind`, answered with the one kind of `answers`, or with nothing when it holds none, as a named
    /// protocol's `Carries` lists them.
    ///
    /// # Panics
    ///
    /// When `answers` holds more than one kind, which a handler cannot answer with: in a constant, the build stops.
    #[must_use]
    pub const fn answered(kind: KindId, answers: &[KindId]) -> Self {
        Self { kind, answer: AnsweredWith::of(answers) }
    }

    /// Whether a type that declares `declared` keeps it, as [`Declared::keeps`] reads it (ADR-0054, ADR-0059).
    #[must_use]
    pub fn kept_by(self, declared: &Declared) -> bool {
        declared.keeps(self)
    }

    /// What it is ordered by among reliances: its kind, then its answer, none first.
    pub(crate) const fn order(self) -> (u64, u64, bool) {
        match self.answer.id() {
            None => (bits(self.kind), 0, false),
            Some(answer) => (bits(self.kind), bits(answer), true),
        }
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
        if let Some(answer) = self.answer.id() {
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
            0 => AnsweredWith::NOTHING,
            1 => AnsweredWith::named(kind_at(bytes.get(9..Self::BYTES)?)?)?,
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
    /// What a proof of the protocol whose kinds, each answered as it says, are `relying`, in order, reads.
    #[must_use]
    pub const fn new(relying: &'static [Relying]) -> Self {
        Self { id: ProtocolId::of(relying), relying }
    }

    /// Its id.
    #[must_use]
    pub const fn id(&self) -> ProtocolId {
        self.id
    }

    /// Each of the protocol's kinds, with what a reference proven for it allows that kind to be answered with.
    #[must_use]
    pub const fn relying(&self) -> &'static [Relying] {
        self.relying
    }

    /// Whether a type that declares `declared` keeps every one of the protocol's kinds, each as [`Declared::keeps`]
    /// reads it: the one check every proof makes, a cast, a guard proving a sender, a spawn by name, and a move
    /// (ADR-0016, ADR-0054, ADR-0059).
    #[allow(clippy::inline_always, reason = "read by every cast, where the protocol's kinds are constants to fold")]
    #[inline(always)]
    #[must_use]
    pub fn kept_by(&self, declared: &Declared) -> bool {
        self.relying.iter().all(|relying| declared.keeps(*relying))
    }
}

impl fmt::Display for Relying {
    /// The reliance, as a line of the log names it: its kind and its answer by their ids.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let kind = bits(self.kind);
        match self.answer.id() {
            None => write!(f, "kind {kind:#018x}, told"),
            Some(answer) => write!(f, "kind {kind:#018x}, answered with {:#018x}", bits(answer)),
        }
    }
}

impl fmt::Display for HeldBy {
    /// The holder, as a line of the log names it: by its path, or as one that has ended.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Actor(path) => write!(f, "{path}"),
            Self::Ended => f.write_str("an actor that has ended"),
        }
    }
}

impl fmt::Display for Unkept {
    /// The reliance and its holder, as a line of the log names them.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}, by {}", self.relying, self.by)
    }
}

impl Reliances {
    /// Notes one more holder of `relying`: held from now on, when it was not.
    pub fn relied(&mut self, relying: Relying) {
        match self.find(relying) {
            Ok(at) => self.held[at].holders = self.held[at].holders.saturating_add(1),
            Err(at) => self.held.insert(at, Reliance { relying, holders: 1 }),
        }
    }

    /// Notes one fewer holder of `relying`: released when that was its last. Nothing when it is not held.
    pub fn unrelied(&mut self, relying: Relying) {
        let Ok(at) = self.find(relying) else {
            return;
        };
        let holders = self.held[at].holders - 1;
        if holders == 0 {
            self.held.remove(at);
        } else {
            self.held[at].holders = holders;
        }
    }

    /// Each reliance, with its holders, ordered by kind, then answer.
    #[must_use]
    pub fn all(&self) -> &[Reliance] {
        &self.held
    }

    /// Where `relying` is among its reliances, or would be.
    fn find(&self, relying: Relying) -> Result<usize, usize> {
        self.held.binary_search_by_key(&relying.order(), |reliance| reliance.relying.order())
    }
}

impl Relies {
    /// What an actor whose type declares `declared` is relied on for as it is made: nothing yet of a guest, and never
    /// anything of a native actor.
    #[must_use]
    pub fn of(declared: &Declared) -> Self {
        if declared.moves() {
            Self::On(Box::default())
        } else {
            Self::Nothing
        }
    }

    /// Notes one more holder of `relying`, of a guest's, as [`Reliances::relied`] does.
    pub fn relied(&mut self, relying: Relying) {
        if let Self::On(reliances) = self {
            reliances.relied(relying);
        }
    }

    /// Notes one fewer holder of `relying`, of a guest's, as [`Reliances::unrelied`] does.
    pub fn unrelied(&mut self, relying: Relying) {
        if let Self::On(reliances) = self {
            reliances.unrelied(relying);
        }
    }

    /// What it holds: nothing, for an actor whose reliances are not kept.
    #[must_use]
    pub fn reliances(&self) -> &Reliances {
        match self {
            Self::Nothing => &NONE,
            Self::On(reliances) => reliances,
        }
    }
}

impl Relied<'_> {
    /// What an actor a table does not hold, ended or never made, is relied on for: nothing.
    #[must_use]
    pub const fn unheld() -> Self {
        Self::Guest { reliances: &NONE }
    }
}

impl Proven {
    /// What it is ordered by among a holder's proofs: its guest, then its protocol.
    const fn key(&self) -> (u64, ProtocolId) {
        (self.on, self.protocol)
    }
}

impl HolderSet {
    /// Whether its actor proved the protocol `proving` reads of the guest `on` stands for before, of the type
    /// `declared` declares, the guest's as the step began: then it relies on the guest for every kind of it, which the
    /// guest keeps, as a guest moves only onto code that keeps what it is relied on for (ADR-0054).
    #[inline]
    #[must_use]
    pub fn proven(&self, on: ActorId, proving: &Proving, declared: &Declared) -> bool {
        self.holds_proof(on, proving.id, declared)
    }

    /// Whether its actor proved the protocol of the id `protocol` of the guest `on` stands for before, of the type
    /// `declared` declares, as [`Self::proven`] says.
    #[inline]
    #[must_use]
    pub fn holds_proof(&self, on: ActorId, protocol: ProtocolId, declared: &Declared) -> bool {
        let found = self.proven.binary_search_by_key(&(on.bits(), protocol), Proven::key);
        let Ok(at) = found else {
            return false;
        };

        self.proven.get(at).is_some_and(|proven| ptr::eq(proven.read.as_declared(), declared))
    }

    /// Relies, as the actor `by`, on the guest `on` stands for for each of `relying`, the kinds and answers of the
    /// protocol of the id `protocol`, which a proof checked of the type `read` declares: adds each it does not hold
    /// yet, asking into `effects` for each that the guest be relied on for it and that the table note who holds it,
    /// and notes the protocol proven of that type. Nothing of a native actor, whose code never moves (ADR-0054). Kept
    /// out of line, as a proof that relies on a guest for something new is rare beside one that finds it proven.
    ///
    /// Once the set has doubled since it was last pruned, it first drops what it holds of each other guest that
    /// `has_ended` says has ended, as the turn sees the table, and asks into `effects` that the table's copy drop it
    /// too.
    #[cold]
    #[inline(never)]
    pub fn rely(
        &mut self,
        (by, on): (Seated, ActorId),
        (protocol, read): (ProtocolId, DeclaredRef),
        relying: impl IntoIterator<Item = Relying>,
        (has_ended, effects): (&dyn Fn(ActorId) -> bool, &mut Vec<Effect>),
    ) {
        if !read.moves() {
            return;
        }
        if self.held.len() >= 2 * self.kept {
            self.prune((by, on), has_ended, effects);
        }
        for relying in relying {
            let added = self.add(on, relying);
            if added {
                effects.push(Effect::new(by, What::Relied { on, relying }));
                effects.push(Effect::new(by, What::Holding { on, relying }));
            }
        }
        self.note_proven(on, protocol, read);
    }

    /// Holds what [`Self::rely`] relies on, asking for nothing: a set built apart, of what a guest that moves holds once
    /// it has moved, which its seat's set is then made, as [`Self::moved`] asks (ADR-0054). Nothing of a native actor.
    pub fn hold(
        &mut self,
        on: ActorId,
        (protocol, read): (ProtocolId, DeclaredRef),
        relying: impl IntoIterator<Item = Relying>,
    ) {
        if !read.moves() {
            return;
        }
        for relying in relying {
            self.add(on, relying);
        }
        self.note_proven(on, protocol, read);
    }

    /// Makes it `onto`, what its actor, `by`, a guest, holds once it has moved, as [`Self::hold`] built it: asks into
    /// `effects`, for each reliance it held that `onto` does not, that its guest be relied on for it by one fewer holder
    /// and the table drop it from its copy, and for each one `onto` holds that it did not, that its guest be relied on
    /// for it and the table note who holds it (ADR-0054). What it proved before is of code the guests it proved may
    /// have left with the move, so only `onto`'s proofs are kept.
    pub fn moved(&mut self, by: Seated, onto: &Self, effects: &mut Vec<Effect>) {
        for &(on, relying) in &self.held {
            if !onto.relies(on, relying) {
                effects.push(Effect::new(by, What::Unrelied { on, relying }));
                effects.push(Effect::new(by, What::Unheld { on, relying }));
            }
        }
        for &(on, relying) in &onto.held {
            if !self.relies(on, relying) {
                effects.push(Effect::new(by, What::Relied { on, relying }));
                effects.push(Effect::new(by, What::Holding { on, relying }));
            }
        }

        self.held.clone_from(&onto.held);
        self.proven.clone_from(&onto.proven);
        self.kept = self.held.len();
    }

    /// Where it holds that it relies on the guest `on` stands for for `relying`, or would.
    fn find(&self, on: ActorId, relying: Relying) -> Result<usize, usize> {
        let key = (on.bits(), relying.order());

        self.held.binary_search_by_key(&key, |(held_on, held)| (held_on.bits(), held.order()))
    }

    /// Whether it relies on the guest `on` stands for for `relying`.
    fn relies(&self, on: ActorId, relying: Relying) -> bool {
        self.find(on, relying).is_ok()
    }

    /// Adds that it relies on the guest `on` stands for for `relying`: whether it did not already.
    fn add(&mut self, on: ActorId, relying: Relying) -> bool {
        let Err(at) = self.find(on, relying) else {
            return false;
        };
        self.held.insert(at, (on, relying));

        true
    }

    /// Notes the protocol of the id `protocol` proven of the guest `on` stands for, of the type `read` declares.
    fn note_proven(&mut self, on: ActorId, protocol: ProtocolId, read: DeclaredRef) {
        let proven = Proven { on: on.bits(), protocol, read };
        match self.proven.binary_search_by_key(&proven.key(), Proven::key) {
            Ok(at) => self.proven[at] = proven,
            Err(at) => self.proven.insert(at, proven),
        }
    }

    /// Drops what it holds of each guest but `on`, the one its actor, `by`, proves now, that `has_ended` says has
    /// ended, asking into `effects`, for each such guest, that the table drop its copy too. A guest that ended let go
    /// of what it was relied on for with its entry, so nothing is asked of its counts (ADR-0054).
    fn prune(&mut self, (by, on): (Seated, ActorId), has_ended: &dyn Fn(ActorId) -> bool, effects: &mut Vec<Effect>) {
        let ended = |guest: ActorId| guest != on && has_ended(guest);
        // Entries are ordered by their guest, so each guest is looked up once, as its first entry is met.
        let mut last = (on, false);
        self.held.retain(|&(guest, _)| {
            if guest != last.0 {
                last = (guest, ended(guest));
                if last.1 {
                    effects.push(Effect::new(by, What::Unholding { on: guest }));
                }
            }

            !last.1
        });
        self.proven.retain(|proven| !ended(ActorId::new(proven.on)));
        self.kept = self.held.len();
    }

    /// Relies, as `by`, on every live singleton guest that `declared` depends on by typed path, asking into `effects`
    /// for each reliance not yet held (ADR-0022, ADR-0054, ADR-0075). Native targets and keyed paths are skipped.
    pub fn rely_depends(
        &mut self,
        by: Seated,
        declared: &Declared,
        mut resolve: impl FnMut(&ActorPath, KindKey, bool) -> Option<(ActorId, DeclaredRef)>,
        has_ended: &dyn Fn(ActorId) -> bool,
        effects: &mut Vec<Effect>,
    ) {
        for segment in declared.depends() {
            let relying = segment.relying();
            if relying.is_empty() {
                continue;
            }
            let Some(path) = segment.singletons() else {
                continue;
            };
            let Some((on, target)) = resolve(&path, segment.key, segment.replaceable) else {
                continue;
            };
            if !target.moves() {
                continue;
            }
            let protocol = ProtocolId::of(relying);
            if !self.holds_proof(on, protocol, &target) {
                self.rely((by, on), (protocol, target), relying.iter().copied(), (has_ended, effects));
            }
        }
    }

    /// Holds what [`Self::rely_depends`] relies on, asking for nothing: for a guest staging a move onto `declared`,
    /// whose seat diffs its holder set once the move commits (ADR-0054, ADR-0075).
    pub fn hold_depends(
        &mut self,
        declared: &Declared,
        mut resolve: impl FnMut(&ActorPath, KindKey, bool) -> Option<(ActorId, DeclaredRef)>,
    ) {
        for segment in declared.depends() {
            let relying = segment.relying();
            if relying.is_empty() {
                continue;
            }
            let Some(path) = segment.singletons() else {
                continue;
            };
            let Some((on, target)) = resolve(&path, segment.key, segment.replaceable) else {
                continue;
            };
            if !target.moves() {
                continue;
            }
            let protocol = ProtocolId::of(relying);
            self.hold(on, (protocol, target), relying.iter().copied());
        }
    }

    /// Lets go of everything it holds as its actor, `by`, ends: asks into `effects`, for each reliance it holds, that
    /// its guest be relied on for it by one fewer holder (ADR-0054).
    pub fn release(&mut self, by: Seated, effects: &mut Vec<Effect>) {
        self.proven.clear();
        let released = self.held.drain(..).map(|(on, relying)| Effect::new(by, What::Unrelied { on, relying }));

        effects.extend(released);
    }
}

impl Reliant<'_> {
    /// The same, lent for a shorter while.
    pub fn reborrow(&mut self) -> Reliant<'_> {
        match self {
            Self::Here(held) => Reliant::Here(held),
            Self::Hosted => Reliant::Hosted,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{SeatNumber, Spawner, Start, StateSchema, Stop, Tick};
    use aethereal_data::{Keyed, Kind};

    /// A declaration of a guest's type that handles nothing, its own: one of the types of one kind a guest moves
    /// between.
    fn declared() -> DeclaredRef {
        let id = KindId::of::<Tick>();
        let declared = Declared::new(
            Tick::NAME,
            id,
            Tick::KEY,
            StateSchema::of::<Tick>(),
            id,
            StateSchema::of::<Tick>(),
            Keyed::Singleton,
            Spawner::Anyone,
            &[],
            &[],
            &[],
        );

        DeclaredRef::shared(declared.by_guest())
    }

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
        let written: Vec<u8> = relying.iter().flat_map(|relying| relying.to_bytes()).collect();

        assert_eq!(ProtocolId::of(&relying), ProtocolId::written(&written));
    }

    #[test]
    fn a_proof_is_found_made_only_of_the_code_it_read() {
        // Catches a holder that finds a proof made of code its guest has since left, in the step it moved in, which the
        // move did not check against what the proof relied on: a cast that finds it would not read the guest's new
        // type. A proof made again of the new code is found, and asks for no kind it holds already.
        let protocol = ProtocolId::of(&relying());
        let (by, on) = (Seated { id: ActorId::new(1), seat: SeatNumber::new(1) }, ActorId::new(2));
        let (first, second) = (declared(), declared());
        let mut held = HolderSet::default();
        let mut effects = Vec::new();

        let relied =
            |effects: &[Effect]| effects.iter().filter(|effect| matches!(effect.what(), What::Relied { .. })).count();

        let none_ended = |_: ActorId| false;

        held.rely((by, on), (protocol, first.clone()), relying(), (&none_ended, &mut effects));
        let asked_first = relied(&effects);
        let found_on_second = held.holds_proof(on, protocol, &second);
        held.rely((by, on), (protocol, second.clone()), relying(), (&none_ended, &mut effects));

        assert_eq!(asked_first, 2);
        assert!(held.holds_proof(on, protocol, &second));
        assert!(!found_on_second, "a proof of the code the guest left is not found of the code it runs");
        assert!(!held.holds_proof(on, protocol, &first));
        assert_eq!(relied(&effects), 2, "a proof made again asks for no kind it holds already");
    }
}
