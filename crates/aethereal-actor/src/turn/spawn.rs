//! A spawn: a child stood up beneath the actor whose turn or `begin` it is, of a type that may stand there and that its
//! actor's type lists among what it spawns, or by its kind's name under a protocol its actor's type lists
//! (ADR-0022, ADR-0059).

#[cfg(feature = "std")]
use super::Origin;
use super::{Beginning, Doing, Refused};
use crate::guard::Guard;
use crate::{Actor, ActorRef, ListsChild, PlacesBeneath};
#[cfg(feature = "std")]
use crate::{Actors, Listed, ProtocolRef};
#[cfg(feature = "std")]
use aethereal_data::{ActorKey, Encode, KeyName, Kind, KindName};

/// What spawns a child: a turn, or a `begin`, of an actor of type `Me`, the child's type found in `Me`'s `Spawns` at
/// `I`, its place, which the compiler infers (ADR-0059). A trait, so the place is inferred while the child's type is
/// named at the call, `turn.spawn::<Camera>(&(), config)`: bring it into scope with `use aethereal_actor::Spawn`.
///
/// Generic code that spawns a type an [`Each<L>`](crate::Each) lists names the place, [`Through`](crate::Through) the
/// path into `L` it carries: `Spawn::<Me, Through<P>>::spawn::<T>(turn, &(), config)`.
pub trait Spawn<Me: Actor, I> {
    /// Stands up a child of type `C` under `key`, running its `begin` here, and answers with a reference to it. It
    /// builds only when `C` may stand beneath this actor's type, as its parent says ([`PlacesBeneath`]), and this actor's
    /// type lists `C` among what it spawns ([`ListsChild`]). `C` is inferred from where the reference goes, or named at
    /// the call, `turn.spawn::<Camera>(&(), config)` (ADR-0022, ADR-0059).
    ///
    /// The child takes its own mail. It is live once the engine applies this turn's effects.
    ///
    /// A type that spawns what stands beneath another does not build, though it lists it:
    ///
    /// ```compile_fail,E0277
    /// use aethereal_actor::{Fault, Turn, actor};
    /// use aethereal_data::Plain;
    ///
    /// #[derive(Plain)]
    /// #[kind(name = "aether.doc.host")]
    /// struct Host;
    ///
    /// #[actor(spawns(Lens))]
    /// impl Host {
    ///     fn begin(host: Host) -> Result<Self, Fault> {
    ///         Ok(host)
    ///     }
    ///
    ///     #[tell]
    ///     fn lens(&mut self, lens: Lens, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
    ///         let _ = turn.spawn::<Lens>(&(), lens);
    ///
    ///         Ok(())
    ///     }
    /// }
    ///
    /// // Stands beneath itself, not a `Host`.
    /// #[derive(Plain)]
    /// #[kind(name = "aether.doc.lens")]
    /// struct Lens;
    ///
    /// #[actor(parent = Lens)]
    /// impl Lens {
    ///     fn begin(lens: Lens) -> Result<Self, Fault> {
    ///         Ok(lens)
    ///     }
    /// }
    /// ```
    ///
    /// # Errors
    ///
    /// Why the child was not stood up, as [`Refused`] says.
    fn spawn<C>(&mut self, key: &C::Key, config: C::Config) -> Result<ActorRef<C>, Refused>
    where
        C: Actor,
        C::Parent: PlacesBeneath<Me, C>,
        Me::Spawns: ListsChild<Me, C, I>;

    /// Stands up a child of type `C` under `key` whose code is the blob `origin` names, running its `begin` here in the
    /// blob, and answers with a reference to it (ADR-0009, ADR-0054): [`Origin::Head`], the head the heads view shows
    /// for `C`'s kind as this turn's step began, or [`Origin::Blob`], a blob this actor holds. It builds as
    /// [`spawn`](Self::spawn) does.
    ///
    /// # Errors
    ///
    /// [`Refused::NoHead`] when `C`'s kind has no head, [`Refused::NotMade`] when the blob makes no actor of `C`'s
    /// type, and why the child was not stood up otherwise, as [`Refused`] says.
    #[cfg(feature = "std")]
    fn spawn_from<C>(&mut self, origin: Origin<'_>, key: &C::Key, config: &C::Config) -> Result<ActorRef<C>, Refused>
    where
        C: Actor,
        C::Parent: PlacesBeneath<Me, C>,
        Me::Spawns: ListsChild<Me, C, I>;

    /// Stands up a child of the kind named `kind` under `key`, from the head the heads view shows for the kind as this
    /// turn's step began, running its `begin` here in the head's code, and answers with a reference to it proven for
    /// the named protocol `P` (ADR-0054, ADR-0059). It builds only when this actor's type lists `P` among what it
    /// spawns ([`ListsChild`]), as a parent spawns guests published after it was built, which no type of its program
    /// names: `#[actor(spawns(Pinned))]`, then `turn.spawn_named::<Pinned>(&kind, &key, &config)`.
    ///
    /// The child is relied on for every kind of `P` with the answer `P` carries it with, held by this actor until it
    /// ends, which every code the child moves onto must keep (ADR-0054).
    ///
    /// ```
    /// use aethereal_actor::{Fault, Turn, actor, protocol};
    /// use aethereal_data::{KindName, Plain};
    ///
    /// #[derive(Plain)]
    /// #[kind(name = "aether.doc.pin")]
    /// struct Pin;
    ///
    /// /// A word to pin a screen of the kind `kind`, configured by a pin.
    /// #[derive(Plain)]
    /// #[kind(name = "aether.doc.screen")]
    /// struct Screen {
    ///     kind: KindName,
    /// }
    ///
    /// #[protocol(Pin)]
    /// struct Pinned;
    ///
    /// #[derive(Plain)]
    /// #[kind(name = "aether.doc.cork_board")]
    /// struct CorkBoard {
    ///     pinned: u64,
    /// }
    ///
    /// #[actor(spawns(Pinned))]
    /// impl CorkBoard {
    ///     fn begin(board: CorkBoard) -> Result<Self, Fault> {
    ///         Ok(board)
    ///     }
    ///
    ///     #[tell]
    ///     fn screen(&mut self, screen: Screen, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
    ///         let Ok(pinned) = turn.spawn_named::<Pinned>(&screen.kind, &self.pinned, &Pin) else {
    ///             return Ok(());
    ///         };
    ///         turn.to(pinned).send(&Pin)?;
    ///         self.pinned += 1;
    ///
    ///         Ok(())
    ///     }
    /// }
    /// ```
    ///
    /// A type that spawns by name under a protocol its list leaves out does not build:
    ///
    /// ```compile_fail,E0277
    /// use aethereal_actor::{Fault, Turn, actor, protocol};
    /// use aethereal_data::{KindName, Plain};
    ///
    /// #[derive(Plain)]
    /// #[kind(name = "aether.doc.pin")]
    /// struct Pin;
    ///
    /// #[protocol(Pin)]
    /// struct Pinned;
    ///
    /// #[derive(Plain)]
    /// #[kind(name = "aether.doc.cork_board")]
    /// struct CorkBoard;
    ///
    /// #[actor]
    /// impl CorkBoard {
    ///     fn begin(board: CorkBoard) -> Result<Self, Fault> {
    ///         Ok(board)
    ///     }
    ///
    ///     #[tell]
    ///     fn pin(&mut self, pin: Pin, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
    ///         let _ = turn.spawn_named::<Pinned>(&KindName::new("aether.doc.screen"), &(), &pin);
    ///
    ///         Ok(())
    ///     }
    /// }
    /// ```
    ///
    /// # Errors
    ///
    /// [`Refused::NoHead`] when the kind has no head; [`Refused::Unplaced`] when the head's type does not stand beneath
    /// this actor's type, as its parent says, or is not keyed as `key` is; [`Refused::Nonconforming`] when it does not
    /// take every kind of `P`, or answers one `P` carries as answered with another kind or none;
    /// [`Refused::Config`] when it is not configured by `config`'s kind; and why the child was not stood up otherwise,
    /// as [`Refused`] says. Each is found before any of the child's code runs, but a `begin` that fails.
    #[cfg(feature = "std")]
    fn spawn_named<P>(
        &mut self,
        kind: &KindName,
        key: &impl ActorKey,
        config: &(impl Kind + Encode<Actors>),
    ) -> Result<ProtocolRef<P>, Refused>
    where
        P: Listed,
        Me::Spawns: ListsChild<Me, P, I>;

    /// Stands up a child of the kind named `kind` under `key`, from `origin` ([`Origin::Head`], [`Origin::Blob`], or
    /// [`Origin::Locked`]), proven for the named protocol `P` (ADR-0054, ADR-0059).
    ///
    /// # Errors
    ///
    /// As [`spawn_named`](Self::spawn_named) says, plus [`Refused::NotMade`] when an [`Origin::Blob`] or
    /// [`Origin::Locked`] blob makes no actor of `kind`.
    #[cfg(feature = "std")]
    fn spawn_named_from<P>(
        &mut self,
        origin: Origin<'_>,
        kind: &KindName,
        key: &impl ActorKey,
        config: &(impl Kind + Encode<Actors>),
    ) -> Result<ProtocolRef<P>, Refused>
    where
        P: Listed,
        Me::Spawns: ListsChild<Me, P, I>;

    /// Stands up a child of the kind named `kind` under dynamic optional `key` (`None` for a singleton, `Some(key)` for
    /// an instanced actor), from its published head, validating `config_bytes` against `Declared::config_schema()`
    /// (ADR-0054, ADR-0059, ADR-0075).
    ///
    /// # Errors
    ///
    /// As [`spawn_named`](Self::spawn_named) says, with [`Refused::Config`] when `config_bytes` do not validate against
    /// the head type's config schema.
    #[cfg(feature = "std")]
    fn spawn_named_raw<P>(
        &mut self,
        kind: &KindName,
        key: Option<&KeyName>,
        config_bytes: &[u8],
    ) -> Result<ProtocolRef<P>, Refused>
    where
        P: Listed,
        Me::Spawns: ListsChild<Me, P, I>;

    /// Stands up a child of the kind named `kind` under dynamic optional `key`, from `origin` ([`Origin::Head`],
    /// [`Origin::Blob`], or [`Origin::Locked`]), validating `config_bytes` against `Declared::config_schema()`
    /// (ADR-0054, ADR-0059, ADR-0075).
    ///
    /// # Errors
    ///
    /// As [`spawn_named_raw`](Self::spawn_named_raw) says, plus [`Refused::NotMade`] when an [`Origin::Blob`] or
    /// [`Origin::Locked`] blob makes no actor of `kind`.
    #[cfg(feature = "std")]
    fn spawn_named_raw_from<P>(
        &mut self,
        origin: Origin<'_>,
        kind: &KindName,
        key: Option<&KeyName>,
        config_bytes: &[u8],
    ) -> Result<ProtocolRef<P>, Refused>
    where
        P: Listed,
        Me::Spawns: ListsChild<Me, P, I>;
}

impl<Me: Actor, F: Guard<Me>, I> Spawn<Me, I> for Doing<'_, Me, F, super::SyncTurn> {
    fn spawn<C>(&mut self, key: &C::Key, config: C::Config) -> Result<ActorRef<C>, Refused>
    where
        C: Actor,
        C::Parent: PlacesBeneath<Me, C>,
        Me::Spawns: ListsChild<Me, C, I>,
    {
        self.seat.spawn::<C>(self.instances, key, config)
    }

    #[cfg(feature = "std")]
    fn spawn_from<C>(&mut self, origin: Origin<'_>, key: &C::Key, config: &C::Config) -> Result<ActorRef<C>, Refused>
    where
        C: Actor,
        C::Parent: PlacesBeneath<Me, C>,
        Me::Spawns: ListsChild<Me, C, I>,
    {
        self.seat.spawn_from::<C>(self.instances, origin, key, config)
    }

    #[cfg(feature = "std")]
    fn spawn_named<P>(
        &mut self,
        kind: &KindName,
        key: &impl ActorKey,
        config: &(impl Kind + Encode<Actors>),
    ) -> Result<ProtocolRef<P>, Refused>
    where
        P: Listed,
        Me::Spawns: ListsChild<Me, P, I>,
    {
        self.seat.spawn_named::<P, _, _>(self.instances, kind, key, config)
    }

    #[cfg(feature = "std")]
    fn spawn_named_from<P>(
        &mut self,
        origin: Origin<'_>,
        kind: &KindName,
        key: &impl ActorKey,
        config: &(impl Kind + Encode<Actors>),
    ) -> Result<ProtocolRef<P>, Refused>
    where
        P: Listed,
        Me::Spawns: ListsChild<Me, P, I>,
    {
        self.seat.spawn_named_from::<P, _, _>(self.instances, origin, kind, key, config)
    }

    #[cfg(feature = "std")]
    fn spawn_named_raw<P>(
        &mut self,
        kind: &KindName,
        key: Option<&KeyName>,
        config_bytes: &[u8],
    ) -> Result<ProtocolRef<P>, Refused>
    where
        P: Listed,
        Me::Spawns: ListsChild<Me, P, I>,
    {
        self.seat.spawn_named_raw::<P>(self.instances, kind, key, config_bytes)
    }

    #[cfg(feature = "std")]
    fn spawn_named_raw_from<P>(
        &mut self,
        origin: Origin<'_>,
        kind: &KindName,
        key: Option<&KeyName>,
        config_bytes: &[u8],
    ) -> Result<ProtocolRef<P>, Refused>
    where
        P: Listed,
        Me::Spawns: ListsChild<Me, P, I>,
    {
        self.seat.spawn_named_raw_from::<P>(self.instances, origin, kind, key, config_bytes)
    }
}

impl<Me: Actor, I> Spawn<Me, I> for Beginning<'_, Me> {
    fn spawn<C>(&mut self, key: &C::Key, config: C::Config) -> Result<ActorRef<C>, Refused>
    where
        C: Actor,
        C::Parent: PlacesBeneath<Me, C>,
        Me::Spawns: ListsChild<Me, C, I>,
    {
        self.seat.spawn::<C>(self.instances, key, config)
    }

    #[cfg(feature = "std")]
    fn spawn_from<C>(&mut self, origin: Origin<'_>, key: &C::Key, config: &C::Config) -> Result<ActorRef<C>, Refused>
    where
        C: Actor,
        C::Parent: PlacesBeneath<Me, C>,
        Me::Spawns: ListsChild<Me, C, I>,
    {
        self.seat.spawn_from::<C>(self.instances, origin, key, config)
    }

    #[cfg(feature = "std")]
    fn spawn_named<P>(
        &mut self,
        kind: &KindName,
        key: &impl ActorKey,
        config: &(impl Kind + Encode<Actors>),
    ) -> Result<ProtocolRef<P>, Refused>
    where
        P: Listed,
        Me::Spawns: ListsChild<Me, P, I>,
    {
        self.seat.spawn_named::<P, _, _>(self.instances, kind, key, config)
    }

    #[cfg(feature = "std")]
    fn spawn_named_from<P>(
        &mut self,
        origin: Origin<'_>,
        kind: &KindName,
        key: &impl ActorKey,
        config: &(impl Kind + Encode<Actors>),
    ) -> Result<ProtocolRef<P>, Refused>
    where
        P: Listed,
        Me::Spawns: ListsChild<Me, P, I>,
    {
        self.seat.spawn_named_from::<P, _, _>(self.instances, origin, kind, key, config)
    }

    #[cfg(feature = "std")]
    fn spawn_named_raw<P>(
        &mut self,
        kind: &KindName,
        key: Option<&KeyName>,
        config_bytes: &[u8],
    ) -> Result<ProtocolRef<P>, Refused>
    where
        P: Listed,
        Me::Spawns: ListsChild<Me, P, I>,
    {
        self.seat.spawn_named_raw::<P>(self.instances, kind, key, config_bytes)
    }

    #[cfg(feature = "std")]
    fn spawn_named_raw_from<P>(
        &mut self,
        origin: Origin<'_>,
        kind: &KindName,
        key: Option<&KeyName>,
        config_bytes: &[u8],
    ) -> Result<ProtocolRef<P>, Refused>
    where
        P: Listed,
        Me::Spawns: ListsChild<Me, P, I>,
    {
        self.seat.spawn_named_raw_from::<P>(self.instances, origin, kind, key, config_bytes)
    }
}
