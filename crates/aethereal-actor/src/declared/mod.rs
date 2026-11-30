//! What an actor type declares: what it is configured by, what it handles and answers, what it reaches by typed path,
//! and what it spawns (ADR-0013, ADR-0059).
//!
//! An author writes the declaration as types: one [`Handles`] impl for each
//! kind an actor handles, the handled kinds as a tuple on the
//! [`Actor`](crate::Actor), the types it reaches by typed path as its
//! `Depends`, and the types it spawns as its `Spawns`. Each send is checked at its call against what it is sent
//! through, and a watch builds only for an actor whose type handles endings.
//! The engine reads the same declaration as the plain data here, made from
//! those types when the program is built.

mod depends;
mod handles;
mod identity;
mod list;
mod lists;
mod protocols;
mod spawns;
mod state;
#[cfg(test)]
mod tests;

pub use depends::{Depends, DependsOn, Last, RootIs, RootsHold};
pub use handles::{Handled, HandledList, Handles, Others, Reached, Received, Receives, Untaken};
pub use identity::KindIdentity;
pub use list::{ByName, Down, Each, Many, One, Pick, Through, TypeList, Whole};
pub use lists::{At, Lists};
pub use protocols::{AnsweredAlike, CarriedBy, Carries, Conforms, Covers, HandledBy, Kinds, Listed, Protocol};
pub use spawns::Spawns;
pub use state::StateSchema;

use crate::{AnsweredWith, ChildOf, Placement, Proving, Relying, Spawner, TypeSegment};
use aethereal_data::{ActorKey, ActorPath, Keyed, KindId, KindName};
use core::hint;
use core::marker::PhantomData;

/// What an actor type declares, as the engine reads it: its name, its state's schema, the kind it is configured by,
/// what it reaches by typed path, what it spawns, and what it handles and answers (ADR-0013, ADR-0054, ADR-0059).
#[derive(Debug)]
pub struct Declared {
    name: KindName,
    /// The type's id, made from its name and layout when the program is built: what the engine knows its kind by.
    id: KindId,
    /// The schema of an actor's state, its names included, of the layout `id` is made from: what its state is read by
    /// when it moves onto new code (ADR-0054).
    state: StateSchema,
    /// The kind an actor of it is configured by: what a spawn by name checks the config it is handed against
    /// (ADR-0059).
    config: KindId,
    /// Whether it has one actor or many, each under its own key.
    keyed: Keyed,
    /// Who may spawn an actor of it, as its parent says (ADR-0022).
    spawner: Spawner,
    /// The last segment of the typed path to each type it depends on: what it reaches by typed path (ADR-0059).
    depends: &'static [&'static TypeSegment],
    /// The kind of each type it spawns: what a guest's host checks each spawn its turn makes against (ADR-0059).
    spawns: &'static [KindId],
    /// The declaration of each type it spawns, reached through a call, as a type may spawn its own type or one that
    /// spawns it: what the program's kinds are walked through, from each native type it composes (ADR-0054). None for a
    /// type a guest's section declares, whose module, not the program, holds the types of `spawns`.
    spawned: &'static [Declaring],
    /// Each thing it handles.
    handlers: &'static [Handler],
    /// Which kinds a reference to it may be cast to, and whether an actor of it runs code that may move.
    takes: Takes,
}

/// What reaches the declaration of a type another spawns: a call, so declarations that reach each other are not
/// constants made of each other.
pub type Declaring = fn() -> &'static Declared;

/// Which kinds a type answers a cast for (ADR-0016), and whether an actor of it runs code that may move onto other
/// code (ADR-0054): one field, as every proof reads both, and reads them here in one load.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Takes {
    /// Those it lists, as the program's own code declares them, which never moves.
    Listed,
    /// Those it lists, as a guest's section declares them: an actor of it may move onto other code, so a proof of one
    /// relies on it for what it proves (ADR-0054).
    ListedByGuest,
    /// Every kind: the outside, whose code takes whatever it is handed (ADR-0036). A guest's section has no way to say
    /// it, so no guest does.
    Every,
}

/// What a proof finds of a type in the field every proof reads (ADR-0016, ADR-0054).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Listing {
    /// The program's own code, which never moves: whether the type keeps every kind the proof asks of it, with its
    /// answer, which is all the proof reads.
    Fixed(bool),
    /// A guest's code, which may move: what a proof reads next is whether its holder proved it before.
    Moves,
}

impl Declared {
    /// The declaration of the type named `name`, of id `id`, whose state is of the schema `state`, configured by the
    /// kind `config`, keyed as `keyed`, that `spawner` may spawn, which depends on the types whose typed paths end in
    /// `depends`, spawns the types of the kinds `spawns`, and handles `handlers`.
    #[must_use]
    #[allow(clippy::too_many_arguments, reason = "each is one part of what a type declares, as the engine reads it")]
    pub const fn new(
        name: KindName,
        id: KindId,
        state: StateSchema,
        config: KindId,
        keyed: Keyed,
        spawner: Spawner,
        depends: &'static [&'static TypeSegment],
        spawns: &'static [KindId],
        handlers: &'static [Handler],
    ) -> Self {
        let takes = Takes::Listed;

        Self { name, id, state, config, keyed, spawner, depends, spawns, spawned: &[], handlers, takes }
    }

    /// The same declaration, as a guest's section declares it: an actor of it runs code that may move (ADR-0015,
    /// ADR-0054).
    #[must_use]
    pub(crate) fn by_guest(self) -> Self {
        Self { takes: Takes::ListedByGuest, ..self }
    }

    /// The declaration of the root type named `name`, of id `id`, whose state is of the schema `state`, configured by
    /// the kind `config`, that handles nothing and depends on nothing, and that every kind may be cast to: for the
    /// engine's outside (ADR-0036).
    #[must_use]
    pub const fn taking_every_kind(name: KindName, id: KindId, state: StateSchema, config: KindId) -> Self {
        let (keyed, spawner, takes) = (Keyed::Singleton, Spawner::Nobody, Takes::Every);

        Self { name, id, state, config, keyed, spawner, depends: &[], spawns: &[], spawned: &[], handlers: &[], takes }
    }

    /// The declaration of the actor type `A`, made when the program is built.
    #[must_use]
    pub const fn of<A: ChildOf>() -> &'static Self {
        Of::<A>::DECLARED
    }

    /// The type's name: the kind of every actor of it, in its path.
    #[must_use]
    pub const fn name(&self) -> &KindName {
        &self.name
    }

    /// The type's id: the kind of every actor of it, as the engine knows it.
    #[must_use]
    pub const fn id(&self) -> KindId {
        self.id
    }

    /// The schema of an actor's state, its names included: what its state is read by when it moves onto new code
    /// (ADR-0054).
    #[must_use]
    pub const fn state(&self) -> StateSchema {
        self.state
    }

    /// The kind an actor of it is configured by: what a spawn by name checks the config it is handed against
    /// (ADR-0059).
    #[must_use]
    pub const fn config(&self) -> KindId {
        self.config
    }

    /// Whether it has one actor or many, each under its own key.
    #[must_use]
    pub const fn keyed(&self) -> Keyed {
        self.keyed
    }

    /// Who may spawn an actor of it.
    #[must_use]
    pub const fn spawner(&self) -> Spawner {
        self.spawner
    }

    /// Whether an actor of the type of id `by` may spawn an actor of it, as its parent says (ADR-0022).
    #[must_use]
    pub fn admits(&self, by: KindId) -> bool {
        match self.spawner {
            Spawner::Nobody => false,
            Spawner::Anyone => true,
            Spawner::Own => by == self.id,
            Spawner::Type(id) => by == id,
        }
    }

    /// The last segment of the typed path to each type it depends on: what it reaches by typed path (ADR-0059).
    #[must_use]
    pub const fn depends(&self) -> &'static [&'static TypeSegment] {
        self.depends
    }

    /// The kind of each type it spawns (ADR-0059).
    #[must_use]
    pub const fn spawns(&self) -> &'static [KindId] {
        self.spawns
    }

    /// The declaration of each type it spawns, as the program's own code declares them: none for a type a guest's
    /// section declares (ADR-0054).
    pub fn spawned(&self) -> impl Iterator<Item = &'static Self> + use<> {
        self.spawned.iter().map(|declaring| declaring())
    }

    /// Whether it lists the type of kind `kind` among what it spawns: what a guest's host checks a spawn its turn
    /// makes by, as a native spawn is checked where it is built (ADR-0059).
    #[must_use]
    pub fn spawns_kind(&self, kind: KindId) -> bool {
        self.spawns.contains(&kind)
    }

    /// Whether the actor at `path`, whose root is the first of its segments, stands beneath a root of a type it
    /// depends on: what a typed path it reaches must (ADR-0059).
    #[must_use]
    pub fn depends_beneath(&self, path: &ActorPath) -> bool {
        let root = path.root();

        self.depends.iter().any(|segment| segment.root().name == root.kind())
    }

    /// Each thing it handles.
    #[must_use]
    pub const fn handlers(&self) -> &'static [Handler] {
        self.handlers
    }

    /// Whether the type lists `kind` among the kinds it handles, or takes every kind. A fallback does not count.
    #[must_use]
    pub fn lists(&self, kind: KindId) -> bool {
        self.takes == Takes::Every || self.handles(Role::Kind(kind))
    }

    /// Whether the type lists every one of `kinds`: the kinds of a protocol it takes (ADR-0016).
    #[must_use]
    pub fn lists_all(&self, kinds: &[KindId]) -> bool {
        kinds.iter().all(|kind| self.lists(*kind))
    }

    /// What a proof of the protocol `proving` reads finds of the type, from the one field every proof reads first:
    /// whether it keeps every kind of it, each as [`Self::keeps`] reads it, of the program's own code, which is all such
    /// a proof reads; or that it is a guest's, whose proof reads on (ADR-0016, ADR-0054). Inlined, so a protocol's kinds
    /// fold as constants.
    #[allow(clippy::inline_always, reason = "read by every cast, where the protocol's kinds are constants to fold")]
    #[inline(always)]
    #[must_use]
    pub fn listing(&self, proving: &Proving) -> Listing {
        match self.takes {
            Takes::Listed => Listing::Fixed(proving.relying().iter().all(|relying| self.keeps_listed(*relying))),
            Takes::ListedByGuest => Listing::Moves,
            // Only the outside takes every kind, and few proofs are of it: so the program's own types are tested first.
            Takes::Every => {
                hint::cold_path();
                Listing::Fixed(true)
            }
        }
    }

    /// Whether the type keeps `relying`: it takes every kind, or it lists the kind and answers it with the kind the
    /// reliance allows, when it allows one. A told kind may be answered with anything, as no one who tells it waits for
    /// the answer. The one question a cast, a guard proving a sender, a spawn by name, and a move ask (ADR-0054,
    /// ADR-0059).
    #[allow(clippy::inline_always, reason = "read by every cast, where the protocol's kinds are constants to fold")]
    #[inline(always)]
    #[must_use]
    pub fn keeps(&self, relying: Relying) -> bool {
        self.takes == Takes::Every || self.keeps_listed(relying)
    }

    /// Whether the type lists the kind of `relying`, and answers it as `relying` allows, as [`Self::keeps`] reads it.
    #[allow(clippy::inline_always, reason = "read by every cast, where the protocol's kinds are constants to fold")]
    #[inline(always)]
    fn keeps_listed(&self, relying: Relying) -> bool {
        let handler = self.handlers.iter().find(|handler| handler.role == Role::Kind(relying.kind));
        match (handler, relying.answer.is_nothing()) {
            (None, _) => false,
            (Some(_), true) => true,
            (Some(handler), false) => handler.answer == relying.answer,
        }
    }

    /// Whether an actor of the type runs a guest's code, which may move onto other code (ADR-0054).
    #[must_use]
    pub const fn moves(&self) -> bool {
        matches!(self.takes, Takes::ListedByGuest)
    }

    /// What the type answers mail of `kind` with, one kind or none, when it lists the kind: none when it does not
    /// (ADR-0059).
    #[must_use]
    pub fn answers_to(&self, kind: KindId) -> Option<AnsweredWith> {
        let handler = self.handlers.iter().find(|handler| handler.role == Role::Kind(kind))?;

        Some(handler.answer)
    }

    /// Whether the type takes mail of `kind`: it lists the kind, or it falls back.
    #[must_use]
    pub fn takes(&self, kind: KindId) -> bool {
        self.lists(kind) || self.handles(Role::Others)
    }

    /// Whether the type handles the ending of an actor it watches.
    #[must_use]
    pub fn handles_endings(&self) -> bool {
        self.handles(Role::Ended)
    }

    /// Whether the type handles what became of a request it asks that is answered with a kind `answer` names
    /// (ADR-0017).
    #[must_use]
    pub fn handles_answer(&self, answer: KindId) -> bool {
        self.handles(Role::Answer(answer))
    }

    /// Whether the type handles the stage of `stage`, as [`On`](crate::On) it: what it may subscribe to (ADR-0020).
    #[must_use]
    pub fn stages(&self, stage: KindId) -> bool {
        self.handles(Role::Stage(stage))
    }

    /// The first stage of the program's lifecycle that the type handles, and so may subscribe to, that `runs` does
    /// not hold, when there is one: what an actor of it is refused for where it is made (ADR-0020).
    pub fn unstaged(&self, runs: impl Fn(KindId) -> bool) -> Option<KindId> {
        self.handlers.iter().find_map(|handler| match handler.role {
            Role::Stage(stage) if !runs(stage) => Some(stage),
            _ => None,
        })
    }

    /// The first typed path of singletons the type depends on whose place `live` does not hold, handed its path and
    /// the kind the actor there must be, when there is one: what an actor of it is refused for where it is made
    /// (ADR-0022, ADR-0059). A path with a key is a place actors fill and empty as the program runs, and is not checked.
    pub fn missing(&self, live: impl Fn(&ActorPath, KindId) -> bool) -> Option<&'static TypeSegment> {
        self.depends.iter().copied().find(|segment| {
            let Some(path) = segment.singletons() else {
                return false;
            };

            !live(&path, segment.kind)
        })
    }

    /// Whether one of the type's handlers is for `role`.
    fn handles(&self, role: Role) -> bool {
        self.handlers.iter().any(|handler| handler.role == role)
    }
}

impl PartialEq for Declared {
    /// Whether the two declare the same: all but the names in their states' schemas, which a spawn does not read, as
    /// each id holds its state's layout (ADR-0006), and whether a guest's section or the program declared it, which is
    /// where it was read, not what it declares, nor the declarations of the types it spawns, of the kinds `spawns`
    /// names, which only the program's own code reaches.
    fn eq(&self, other: &Self) -> bool {
        let Self { name, id, state: _, config, keyed, spawner, depends, spawns, spawned: _, handlers, takes } = self;
        let takes_every = *takes == Takes::Every;
        let other_takes_every = other.takes == Takes::Every;

        *name == other.name
            && *id == other.id
            && *config == other.config
            && *keyed == other.keyed
            && *spawner == other.spawner
            && *depends == other.depends
            && *spawns == other.spawns
            && *handlers == other.handlers
            && takes_every == other_takes_every
    }
}

impl Eq for Declared {}

/// The declaration of `A`, as a constant.
struct Of<A>(PhantomData<A>);

impl<A: ChildOf> Of<A> {
    const DECLARED: &'static Declared = &{
        let mut declared = Declared::new(
            A::NAME,
            KindId::of::<A>(),
            StateSchema::of::<A>(),
            KindId::of::<A::Config>(),
            <A::Key as ActorKey>::KEYED,
            <A::Parent as Placement>::SPAWNER,
            <A::Depends as Depends>::CHAINS,
            <A::Spawns as Spawns>::KINDS,
            <A::Handles as HandledList<A>>::HANDLERS,
        );
        // The program's own code reaches the declaration of each type it spawns, which a guest's section does not.
        declared.spawned = <A::Spawns as Spawns>::DECLARING;

        declared.checked()
    };
}

impl Declared {
    /// It, when what it declares holds together: it depends on no two types of one root, as a typed path beneath it
    /// could be found at either (ADR-0059), it handles each kind of answer with one kind of context (ADR-0017), and
    /// each kind with one handler, as mail is handed to a handler by its kind's id alone: two types of one name and
    /// layout are one kind (ADR-0006).
    ///
    /// # Panics
    ///
    /// Panics, as the type's declaration is made when the program is built, stopping the build, when it does not.
    const fn checked(self) -> Self {
        let mut answers_once = true;
        let mut handles_once = true;
        let mut index = 0;
        while index < self.handlers.len() {
            answers_once = answers_once && !answered_after(self.handlers, index);
            handles_once = handles_once && !handled_after(self.handlers, index);
            index += 1;
        }
        let mut roots_once = true;
        let mut index = 0;
        while index < self.depends.len() {
            roots_once = roots_once && !rooted_after(self.depends, index);
            index += 1;
        }
        assert!(handles_once, "false declaration: a type handles one kind with two handlers");
        assert!(answers_once, "false declaration: a type handles one kind of answer with two kinds of context");
        assert!(roots_once, "false declaration: a type depends on two types of one root");

        self
    }
}

/// Whether the type whose path ends in the segment at `index` of `depends` is of the root of a later one's: two
/// entries a typed path beneath that root could be found at.
const fn rooted_after(depends: &[&TypeSegment], index: usize) -> bool {
    let root = depends[index].root().kind;
    let mut later = index + 1;
    while later < depends.len() {
        if depends[later].root().kind.same(root) {
            return true;
        }
        later += 1;
    }

    false
}

/// Whether the handler at `index` of `handlers` is of an answer a later one handles too: the same answer with two
/// kinds of context, which an actor may not handle (ADR-0017).
const fn answered_after(handlers: &[Handler], index: usize) -> bool {
    let Role::Answer(kind) = handlers[index].role else {
        return false;
    };
    let mut later = index + 1;
    while later < handlers.len() {
        if let Role::Answer(other) = handlers[later].role
            && other.same(kind)
        {
            return true;
        }
        later += 1;
    }

    false
}

/// Whether the handler at `index` of `handlers` is of a kind a later one handles too: two types of one name and layout,
/// whose mail the engine could hand to only one of them.
const fn handled_after(handlers: &[Handler], index: usize) -> bool {
    let Role::Kind(kind) = handlers[index].role else {
        return false;
    };
    let mut later = index + 1;
    while later < handlers.len() {
        if let Role::Kind(other) = handlers[later].role
            && other.same(kind)
        {
            return true;
        }
        later += 1;
    }

    false
}

/// A handler an actor type has: what it handles, and the kind it answers with (ADR-0013, ADR-0059).
#[derive(Debug)]
pub struct Handler {
    role: Role,
    /// What it answers its mail with, one kind or nothing, as its handler returns it (ADR-0059): nothing for anything
    /// but mail of a kind, which no sender asks. Held in the handler, beside its role, so a cast that finds the handler
    /// reads its answer with no load of its own.
    answer: AnsweredWith,
    /// The kind it handles and the kind it answers with, as the program's own code is built with them: what the
    /// program's kinds are gathered from (ADR-0054). None for anything but mail of a kind, and for a handler a guest's
    /// section declares, whose kinds its module lists.
    kinds: &'static [KindIdentity],
}

impl Handler {
    /// The handler for `role`, which answers with nothing: a tell's, or one for what is not mail of a kind.
    #[must_use]
    pub const fn new(role: Role) -> Self {
        Self { role, answer: AnsweredWith::NOTHING, kinds: &[] }
    }

    /// The handler for mail of `kind`, which answers it with `answer`, one kind or nothing, as its handler returns it
    /// (ADR-0059).
    #[must_use]
    pub const fn answering(kind: KindId, answer: AnsweredWith) -> Self {
        Self { role: Role::Kind(kind), answer, kinds: &[] }
    }

    /// The same handler, of the program's own code, whose kind and answers are `kinds` as the program is built with
    /// them (ADR-0054).
    #[must_use]
    pub const fn naming(self, kinds: &'static [KindIdentity]) -> Self {
        Self { kinds, ..self }
    }

    /// What it handles.
    #[must_use]
    pub const fn role(&self) -> Role {
        self.role
    }

    /// What it answers with, one kind or nothing: what a cast to a named protocol reads, as the actor's answer to the
    /// kind it handles (ADR-0016, ADR-0059).
    #[must_use]
    pub const fn answer(&self) -> AnsweredWith {
        self.answer
    }

    /// The kind it handles and the kind it answers with, as the program's own code is built with them: none for a
    /// handler a guest's section declares (ADR-0054).
    #[must_use]
    pub const fn kinds(&self) -> &'static [KindIdentity] {
        self.kinds
    }
}

impl PartialEq for Handler {
    /// Whether the two handle the same and answer with the same kind: the ids of the kinds, which hold their names and
    /// layouts, and not what the program's own code alone names them by.
    fn eq(&self, other: &Self) -> bool {
        self.role == other.role && self.answer == other.answer
    }
}

impl Eq for Handler {}

/// One thing an actor type handles (ADR-0013).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// Mail of this kind.
    Kind(KindId),
    /// The ending of an actor it watches.
    Ended,
    /// Mail of any kind it does not list: its fallback.
    Others,
    /// What became of a request it asked whose answer is of this kind (ADR-0017).
    Answer(KindId),
    /// The stage of the program's lifecycle of this kind, which it may subscribe to (ADR-0020).
    Stage(KindId),
}
