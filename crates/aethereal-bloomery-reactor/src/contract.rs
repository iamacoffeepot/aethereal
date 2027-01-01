//! Typed tuple contracts for [`View`](crate::View) subscriptions and [`Reactor`](crate::Reactor) subscriptions,
//! view reads, emissions, and static deployment configuration (ADR-0065).
//!
//! Each contract is expressed as a plain Rust tuple of marker or domain types — `()` for none, `(A,)` for one,
//! `(A, B)` for two, up to 16 elements — so declarations are written once, serialized into bundle manifests, and
//! enforced both at typecheck time on [`ReactorEnv`](crate::ReactorEnv) and at runtime by the host.
//!
//! A subscription tuple also dispatches: [`dispatch_reaction`] and [`dispatch_fold`] hand each entry, decoded, to the
//! [`OnReaction`] or [`OnFold`] handler of every item it matches, and a view or a reactor missing a handler for an item
//! it subscribes to fails to build.

use crate::section::Described;
use crate::{Reactor, ReactorEnv, View, ViewEnv, ViewName};
use aethereal_bloomery_journal::{Entry, ErasedRef, Journaled, KindSchema, Ref};
use aethereal_bloomery_program::{FaultError, Memoized, Program, ProgramName, Transition, decode};
use aethereal_data::constant::same_text;
use aethereal_data::{
    Budget, Decode, IntoKinds, Kind, KindId, KindKey, Migrate, NamedSchema, Plain, SchemaNodes, text,
};
use core::fmt;
use core::future::Future;
use core::marker::PhantomData;

/// A place in a tuple contract, inferred by the compiler where a [`ListsView`] or [`ListsEmission`] bound finds an
/// item.
pub struct At<const PLACE: usize>;

/// Subscribes to or emits journal events of kind `E` (ADR-0065).
pub struct Event<E: Kind>(PhantomData<fn() -> E>);

impl<E: Kind> fmt::Debug for Event<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Event")
    }
}

impl<E: Kind> Clone for Event<E> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<E: Kind> Copy for Event<E> {}

impl<E: Kind> PartialEq for Event<E> {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl<E: Kind> Eq for Event<E> {}

impl<E: Kind> Default for Event<E> {
    fn default() -> Self {
        Self(PhantomData)
    }
}

/// Subscribes to produced artifacts of kind `A`, matching both [`Transition`] and [`Memoized`] entries whose `result`
/// carries `A`'s kind key (ADR-0065).
pub struct Artifact<A: Kind>(PhantomData<fn() -> A>);

impl<A: Kind> fmt::Debug for Artifact<A> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Artifact")
    }
}

impl<A: Kind> Clone for Artifact<A> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<A: Kind> Copy for Artifact<A> {}

impl<A: Kind> PartialEq for Artifact<A> {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl<A: Kind> Eq for Artifact<A> {}

impl<A: Kind> Default for Artifact<A> {
    fn default() -> Self {
        Self(PhantomData)
    }
}

/// Emits a [`Requested`](aethereal_bloomery_program::Requested) run of program `P`, recording its name, input kind, and
/// result kind in the reactor's manifest (ADR-0065).
pub struct Request<P: Program>(PhantomData<fn() -> P>);

impl<P: Program> fmt::Debug for Request<P> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Request")
    }
}

impl<P: Program> Clone for Request<P> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<P: Program> Copy for Request<P> {}

impl<P: Program> PartialEq for Request<P> {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl<P: Program> Eq for Request<P> {}

impl<P: Program> Default for Request<P> {
    fn default() -> Self {
        Self(PhantomData)
    }
}

/// Emits [`Requested`](aethereal_bloomery_program::Requested) runs for programs chosen dynamically at runtime through
/// [`ReactorEnv::request_erased`](crate::ReactorEnv::request_erased) (ADR-0065).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AnyRequest;

/// Emits a [`HeadMoved`](aethereal_bloomery_journal::HeadMoved) event moving a head whose target artifact has kind `K`
/// (ADR-0065).
pub struct MovesHead<K: Kind>(PhantomData<fn() -> K>);

impl<K: Kind> fmt::Debug for MovesHead<K> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("MovesHead")
    }
}

impl<K: Kind> Clone for MovesHead<K> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<K: Kind> Copy for MovesHead<K> {}

impl<K: Kind> PartialEq for MovesHead<K> {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl<K: Kind> Eq for MovesHead<K> {}

impl<K: Kind> Default for MovesHead<K> {
    fn default() -> Self {
        Self(PhantomData)
    }
}

/// One entry in a view's or reactor's subscription manifest (ADR-0065).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Plain)]
#[kind(name = "bloomery.reactor.subscription")]
pub enum Subscription {
    /// Any journal entry whose event kind carries this key.
    Event(KindKey),
    /// Any [`Transition`] or [`Memoized`] entry whose produced `result` artifact carries this kind key.
    Artifact(KindKey),
}

impl Subscription {
    /// Whether `self` and `other` name the same subscription, for `const` deduplication.
    #[must_use]
    pub const fn same(self, other: Self) -> bool {
        match (self, other) {
            (Self::Event(a), Self::Event(b)) | (Self::Artifact(a), Self::Artifact(b)) => a.same(b),
            (Self::Event(_), Self::Artifact(_)) | (Self::Artifact(_), Self::Event(_)) => false,
        }
    }
}

/// One entry in a reactor's emission manifest (ADR-0065).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Plain)]
#[kind(name = "bloomery.reactor.emission")]
pub enum Emission {
    /// Emits a journal event of this kind key.
    Event(KindKey),
    /// Emits a [`Requested`](aethereal_bloomery_program::Requested) run for `program` taking `input` and producing
    /// `result`.
    Request {
        /// The program requested.
        program: ProgramName,
        /// The input artifact's kind key.
        input: KindKey,
        /// The result artifact's kind key.
        result: KindKey,
    },
    /// Emits a [`Requested`](aethereal_bloomery_program::Requested) run for a program chosen at runtime.
    AnyRequest,
    /// Emits a [`HeadMoved`](aethereal_bloomery_journal::HeadMoved) event targeting an artifact of this kind key.
    Head(KindKey),
}

impl Emission {
    /// Whether `self` and `other` name the same emission, for `const` deduplication.
    #[must_use]
    pub const fn same(self, other: Self) -> bool {
        match (self, other) {
            (Self::Event(a), Self::Event(b)) | (Self::Head(a), Self::Head(b)) => a.same(b),
            (
                Self::Request { program: pa, input: ia, result: ra },
                Self::Request { program: pb, input: ib, result: rb },
            ) => same_text(pa.as_str(), pb.as_str()) && ia.same(ib) && ra.same(rb),
            (Self::AnyRequest, Self::AnyRequest) => true,
            _ => false,
        }
    }
}

/// The `result` artifact produced by a [`Transition`] or [`Memoized`] entry, or `None` for any other entry.
#[must_use]
pub fn produced_artifact(entry: &Entry) -> Option<ErasedRef> {
    if entry.kind_key == Transition::KEY && entry.kind_id == KindId::of::<Transition>() {
        decode::<Transition>(&entry.payload).ok().map(|transition| transition.result)
    } else if entry.kind_key == Memoized::KEY && entry.kind_id == KindId::of::<Memoized>() {
        decode::<Memoized>(&entry.payload).ok().map(|memoized| memoized.result)
    } else {
        None
    }
}

/// The typed `Ref<K>` produced by a [`Transition`] or [`Memoized`] entry, for cache-hit-transparent handling of
/// [`Artifact<K>`] subscriptions.
#[must_use]
pub fn produced_ref<K: Kind>(entry: &Entry) -> Option<Ref<K>> {
    produced_artifact(entry)?.typed::<K>()
}

/// Whether `entry` matches at least one subscription in `subscriptions`.
#[must_use]
pub fn matches_subscriptions(entry: &Entry, subscriptions: &[Subscription]) -> bool {
    let mut produced: Option<Option<KindKey>> = None;
    subscriptions.iter().any(|sub| match *sub {
        Subscription::Event(key) => entry.kind_key == key,
        Subscription::Artifact(key) => {
            let result_key =
                *produced.get_or_insert_with(|| produced_artifact(entry).map(|artifact| artifact.kind_key()));
            result_key == Some(key)
        }
    })
}

/// A single subscription item: [`Event<E>`] or [`Artifact<A>`].
pub trait SubscriptionItem: sealed::SubscriptionItemSealed + 'static {
    /// The manifest representation of this subscription.
    const SUBSCRIPTION: Subscription;
}

impl<E: Kind + 'static> SubscriptionItem for Event<E> {
    const SUBSCRIPTION: Subscription = Subscription::Event(E::KEY);
}

impl<A: Kind + 'static> SubscriptionItem for Artifact<A> {
    const SUBSCRIPTION: Subscription = Subscription::Artifact(A::KEY);
}

/// Fetches a historical `KindId`'s recorded [`SchemaNodes`] so a prior-layout journal entry can migrate onto the
/// current Rust type (ADR-0063, ADR-0065).
pub trait SchemaLookup {
    /// Returns the stored schema for `kind_id`, or `None` if unavailable.
    fn read_schema(&mut self, kind_id: KindId) -> impl Future<Output = Option<SchemaNodes>>;
}

/// A [`SubscriptionItem`] that hands its handler what a matching entry carries, typed: the event `E` for an
/// [`Event<E>`] (migrating prior layouts via [`SchemaLookup`] + [`Migrate`]), or the [`Ref<A>`] to the produced artifact
/// for an [`Artifact<A>`], from a [`Transition`] and a [`Memoized`] alike (ADR-0063, ADR-0065).
pub trait Deliverable: SubscriptionItem {
    /// What a matching entry delivers.
    type Delivered;

    /// What `entry` delivers to this item: none when it does not match, and a fault when it matches by kind key but
    /// does not decode or cannot migrate from its stored schema.
    fn deliver<L: SchemaLookup>(
        entry: &Entry,
        schemas: &mut L,
    ) -> impl Future<Output = Option<Result<Self::Delivered, FaultError>>>;
}

impl<E: Kind + Decode<Journaled> + Migrate<Journaled> + 'static> Deliverable for Event<E> {
    type Delivered = E;

    async fn deliver<L: SchemaLookup>(entry: &Entry, schemas: &mut L) -> Option<Result<E, FaultError>> {
        if entry.kind_key != E::KEY {
            return None;
        }
        if entry.kind_id == KindId::of::<E>() {
            return Some(
                decode::<E>(&entry.payload)
                    .map_err(|error| FaultError::new(text!("an entry of {} does not read: {error}", E::NAME))),
            );
        }

        let Some(recorded) = schemas.read_schema(entry.kind_id).await else {
            return Some(Err(FaultError::new(text!(
                "an entry of {} is of another layout and its schema is unavailable",
                E::NAME
            ))));
        };
        let named = NamedSchema::of(&recorded);
        let mut budget = Budget::new(entry.payload.len().saturating_mul(8).max(65_536));
        Some(
            E::migrate(&named, &entry.payload, &mut budget)
                .map_err(|error| FaultError::new(text!("an entry of {} could not migrate: {error}", E::NAME))),
        )
    }
}

impl<A: Kind + 'static> Deliverable for Artifact<A> {
    type Delivered = Ref<A>;

    async fn deliver<L: SchemaLookup>(entry: &Entry, _: &mut L) -> Option<Result<Ref<A>, FaultError>> {
        let produced = produced_artifact(entry)?;
        if produced.kind_key() != A::KEY {
            return None;
        }

        Some(
            produced
                .typed::<A>()
                .ok_or_else(|| FaultError::new(text!("a produced artifact of {} is of another layout", A::NAME))),
        )
    }
}

/// A tuple of [`SubscriptionItem`]s a view or reactor subscribes to (`()` or 1..=16 items).
pub trait SubscriptionSet: sealed::SubscriptionSetSealed + 'static {
    /// The declared subscriptions in declaration order.
    const SUBSCRIPTIONS: &'static [Subscription];
}

impl SubscriptionSet for () {
    const SUBSCRIPTIONS: &'static [Subscription] = &[];
}

/// A tuple of [`View`] types a reactor declares it may query (`()` or 1..=16 views).
pub trait ViewSet: sealed::ViewSetSealed + 'static {
    /// The names of the views in this set, in declaration order.
    const VIEWS: &'static [ViewName];
}

impl ViewSet for () {
    const VIEWS: &'static [ViewName] = &[];
}

/// This [`ViewSet`] lists view `V` at `I`, its place in the tuple, which the compiler infers.
#[diagnostic::on_unimplemented(
    message = "`{Self}` does not declare read access to view `{V}`",
    label = "`{V}` is not listed in this reactor's `type Reads = (...);` tuple",
    note = "add `{V}` to the reactor's `type Reads = (...);` declaration"
)]
pub trait ListsView<V: View, I>: ViewSet {}

/// A single emission item: [`Event<E>`], [`Request<P>`], [`AnyRequest`], or [`MovesHead<K>`].
pub trait EmissionItem: sealed::EmissionItemSealed + 'static {
    /// The manifest representation of this emission.
    const EMISSION: Emission;
}

impl<E: Kind + 'static> EmissionItem for Event<E> {
    const EMISSION: Emission = Emission::Event(E::KEY);
}

impl<P: Program + 'static> EmissionItem for Request<P> {
    const EMISSION: Emission =
        Emission::Request { program: P::NAME, input: <P::Input as Kind>::KEY, result: <P::Result as Kind>::KEY };
}

impl EmissionItem for AnyRequest {
    const EMISSION: Emission = Emission::AnyRequest;
}

impl<K: Kind + 'static> EmissionItem for MovesHead<K> {
    const EMISSION: Emission = Emission::Head(K::KEY);
}

/// A tuple of [`EmissionItem`]s a reactor declares it may emit (`()` or 1..=16 items).
pub trait EmissionSet: sealed::EmissionSetSealed + 'static {
    /// The declared emissions in declaration order.
    const EMISSIONS: &'static [Emission];
}

impl EmissionSet for () {
    const EMISSIONS: &'static [Emission] = &[];
}

/// This [`EmissionSet`] lists emission `Em` at `I`, its place in the tuple, which the compiler infers.
#[diagnostic::on_unimplemented(
    message = "`{Self}` does not declare emission `{Em}`",
    label = "`{Em}` is not listed in this reactor's `type Emits = (...);` tuple",
    note = "add `{Em}` to the reactor's `type Emits = (...);` declaration"
)]
pub trait ListsEmission<Em: EmissionItem, I>: EmissionSet {}

/// Internal form of a reactor's static configuration: `()` for none, or `(K,)` for a `Kind` decoded from the
/// pre-fetched artifact bound on [`ReactorRef::config`](crate::ReactorRef::config).
pub trait ConfigForm: sealed::ConfigFormSealed + 'static {
    /// The decoded configuration value returned by [`ReactorEnv::config`](crate::ReactorEnv::config).
    type Value: 'static;

    /// Compile-time kind description written into the `bloomery.reactors` section, or `None` for `()`.
    const DESCRIBED: Option<Described>;

    /// Runtime schema written into [`ReactorManifest::config`](crate::ReactorManifest::config), or `None` for `()`.
    #[must_use]
    fn schema() -> Option<KindSchema>;

    /// Produces the empty configuration value for an unconfigured reactor.
    ///
    /// # Errors
    ///
    /// Returns a [`FaultError`] when this reactor requires a static config artifact.
    fn decode_empty() -> Result<Self::Value, FaultError>;

    /// Decodes the pre-fetched config artifact `bytes` for a configured reactor.
    ///
    /// # Errors
    ///
    /// Returns a [`FaultError`] when this reactor declares no config or `bytes` do not decode.
    fn decode_bytes(bytes: &[u8]) -> Result<Self::Value, FaultError>;
}

impl ConfigForm for () {
    type Value = ();
    const DESCRIBED: Option<Described> = None;

    fn schema() -> Option<KindSchema> {
        None
    }

    fn decode_empty() -> Result<(), FaultError> {
        Ok(())
    }

    fn decode_bytes(_: &[u8]) -> Result<(), FaultError> {
        Err(FaultError::new(text!("this reactor declares no config")))
    }
}

impl<K: Kind + Decode<Journaled> + 'static> ConfigForm for (K,) {
    type Value = K;
    const DESCRIBED: Option<Described> = Some(Described::of::<K>());

    fn schema() -> Option<KindSchema> {
        Some(KindSchema::of::<K>())
    }

    fn decode_empty() -> Result<K, FaultError> {
        Err(FaultError::new(text!("reactor config artifact is missing")))
    }

    fn decode_bytes(bytes: &[u8]) -> Result<K, FaultError> {
        decode::<K>(bytes).map_err(|error| FaultError::new(text!("reactor config does not decode: {error}")))
    }
}

/// What a reactor declares as its static configuration: `()` for none, or any `K: Kind + Decode<Journaled> + 'static`
/// (resolved through `aethereal_data::IntoKinds`).
pub trait ConfigSpec: IntoKinds<Kinds: ConfigForm> + 'static {}

impl<T: IntoKinds<Kinds: ConfigForm> + 'static> ConfigSpec for T {}

/// A reactor's handler for one item of its [`Subscribes`](Reactor::Subscribes): [`dispatch_reaction`] calls it with
/// what each entry the item matches [delivers](Deliverable), so a reactor never matches an entry's kind key itself.
///
/// A reactor implements it once for every item it subscribes to, and its [`react`](Reactor::react) dispatches:
///
/// ```rust
/// use aethereal_data::{Migrate, Plain};
/// use aethereal_bloomery_journal::Entry;
/// use aethereal_bloomery_program::FaultError;
/// use aethereal_bloomery_reactor::{Event, OnReaction, Reactor, ReactorEnv, ReactorName, dispatch_reaction};
///
/// #[derive(Plain, Migrate)]
/// #[kind(name = "example.on_reaction.ping")]
/// struct Ping(u32);
///
/// #[derive(Plain, Migrate)]
/// #[kind(name = "example.on_reaction.reset")]
/// struct Reset;
///
/// #[derive(Plain)]
/// #[kind(name = "example.on_reaction.pong")]
/// struct Pong(u32);
///
/// #[derive(Default)]
/// struct Answer;
///
/// impl Reactor for Answer {
///     const NAME: ReactorName = ReactorName::new("answer");
///
///     type Subscribes = (Event<Ping>, Event<Reset>);
///     type Reads = ();
///     type Emits = (Event<Pong>,);
///     type Config = ();
///
///     async fn react(&self, entry: &Entry, env: &mut ReactorEnv<Self::Reads, Self::Emits>) -> Result<(), FaultError> {
///         dispatch_reaction(self, entry, env).await
///     }
/// }
///
/// impl OnReaction<Event<Ping>> for Answer {
///     async fn on(
///         &self,
///         _: &Entry,
///         Ping(value): Ping,
///         env: &mut ReactorEnv<Self::Reads, Self::Emits>,
///     ) -> Result<(), FaultError> {
///         Ok(env.emit(&Pong(value))?)
///     }
/// }
///
/// impl OnReaction<Event<Reset>> for Answer {
///     async fn on(
///         &self,
///         _: &Entry,
///         _: Reset,
///         env: &mut ReactorEnv<Self::Reads, Self::Emits>,
///     ) -> Result<(), FaultError> {
///         Ok(env.emit(&Pong(0))?)
///     }
/// }
/// ```
///
/// A reactor that subscribes to an item it has no handler for does not build.
///
/// ```compile_fail,E0277
/// use aethereal_data::{Migrate, Plain};
/// use aethereal_bloomery_journal::Entry;
/// use aethereal_bloomery_program::FaultError;
/// use aethereal_bloomery_reactor::{Event, OnReaction, Reactor, ReactorEnv, ReactorName, dispatch_reaction};
///
/// #[derive(Plain, Migrate)]
/// #[kind(name = "example.on_reaction.ping")]
/// struct Ping(u32);
///
/// #[derive(Plain, Migrate)]
/// #[kind(name = "example.on_reaction.reset")]
/// struct Reset;
///
/// #[derive(Plain)]
/// #[kind(name = "example.on_reaction.pong")]
/// struct Pong(u32);
///
/// #[derive(Default)]
/// struct Answer;
///
/// impl Reactor for Answer {
///     const NAME: ReactorName = ReactorName::new("answer");
///
///     type Subscribes = (Event<Ping>, Event<Reset>);
///     type Reads = ();
///     type Emits = (Event<Pong>,);
///     type Config = ();
///
///     async fn react(&self, entry: &Entry, env: &mut ReactorEnv<Self::Reads, Self::Emits>) -> Result<(), FaultError> {
///         dispatch_reaction(self, entry, env).await
///     }
/// }
///
/// impl OnReaction<Event<Ping>> for Answer {
///     async fn on(
///         &self,
///         _: &Entry,
///         Ping(value): Ping,
///         env: &mut ReactorEnv<Self::Reads, Self::Emits>,
///     ) -> Result<(), FaultError> {
///         Ok(env.emit(&Pong(value))?)
///     }
/// }
/// ```
#[diagnostic::on_unimplemented(
    message = "`{Self}` subscribes to `{Item}` but has no handler for it",
    label = "`{Self}` does not implement `OnReaction<{Item}>`",
    note = "implement `OnReaction<{Item}>` for `{Self}`, or remove `{Item}` from its `type Subscribes = (...);` tuple"
)]
pub trait OnReaction<Item: Deliverable>: Reactor {
    /// Reacts to `entry`, which delivered `value` to `Item`, reading, querying, staging, and emitting through `env`.
    fn on(
        &self,
        entry: &Entry,
        value: Item::Delivered,
        env: &mut ReactorEnv<Self::Reads, Self::Emits, Self::Config>,
    ) -> impl Future<Output = Result<(), FaultError>>;
}

/// A view's handler for one item of its [`Subscribes`](View::Subscribes): [`dispatch_fold`] calls it with what each
/// entry the item matches [delivers](Deliverable), so a view never matches an entry's kind key itself.
///
/// A view implements it once for every item it subscribes to, and its [`fold`](View::fold) dispatches:
///
/// ```rust
/// use aethereal_data::{Migrate, Plain};
/// use aethereal_bloomery_journal::Entry;
/// use aethereal_bloomery_program::FaultError;
/// use aethereal_bloomery_reactor::{Event, OnFold, View, ViewEnv, ViewName, dispatch_fold};
///
/// #[derive(Plain, Migrate)]
/// #[kind(name = "example.on_fold.bump")]
/// struct Bump(u64);
///
/// #[derive(Plain, Migrate)]
/// #[kind(name = "example.on_fold.reset")]
/// struct Reset;
///
/// #[derive(Plain)]
/// #[kind(name = "example.on_fold.total")]
/// struct Total(u64);
///
/// #[derive(Default)]
/// struct Sum(u64);
///
/// impl View for Sum {
///     const NAME: ViewName = ViewName::new("sum");
///
///     type Subscribes = (Event<Bump>, Event<Reset>);
///     type Query = Reset;
///     type Answer = Total;
///
///     async fn fold(&mut self, entry: &Entry, env: &mut ViewEnv) -> Result<(), FaultError> {
///         dispatch_fold(self, entry, env).await
///     }
///
///     fn query(&self, _: &Reset) -> Result<Total, FaultError> {
///         Ok(Total(self.0))
///     }
/// }
///
/// impl OnFold<Event<Bump>> for Sum {
///     async fn on(&mut self, _: &Entry, Bump(by): Bump, _: &mut ViewEnv) -> Result<(), FaultError> {
///         self.0 += by;
///         Ok(())
///     }
/// }
///
/// impl OnFold<Event<Reset>> for Sum {
///     async fn on(&mut self, _: &Entry, _: Reset, _: &mut ViewEnv) -> Result<(), FaultError> {
///         self.0 = 0;
///         Ok(())
///     }
/// }
/// ```
///
/// A view that subscribes to an item it has no handler for does not build.
///
/// ```compile_fail,E0277
/// use aethereal_data::{Migrate, Plain};
/// use aethereal_bloomery_journal::Entry;
/// use aethereal_bloomery_program::FaultError;
/// use aethereal_bloomery_reactor::{Event, OnFold, View, ViewEnv, ViewName, dispatch_fold};
///
/// #[derive(Plain, Migrate)]
/// #[kind(name = "example.on_fold.bump")]
/// struct Bump(u64);
///
/// #[derive(Plain, Migrate)]
/// #[kind(name = "example.on_fold.reset")]
/// struct Reset;
///
/// #[derive(Plain)]
/// #[kind(name = "example.on_fold.total")]
/// struct Total(u64);
///
/// #[derive(Default)]
/// struct Sum(u64);
///
/// impl View for Sum {
///     const NAME: ViewName = ViewName::new("sum");
///
///     type Subscribes = (Event<Bump>, Event<Reset>);
///     type Query = Reset;
///     type Answer = Total;
///
///     async fn fold(&mut self, entry: &Entry, env: &mut ViewEnv) -> Result<(), FaultError> {
///         dispatch_fold(self, entry, env).await
///     }
///
///     fn query(&self, _: &Reset) -> Result<Total, FaultError> {
///         Ok(Total(self.0))
///     }
/// }
///
/// impl OnFold<Event<Bump>> for Sum {
///     async fn on(&mut self, _: &Entry, Bump(by): Bump, _: &mut ViewEnv) -> Result<(), FaultError> {
///         self.0 += by;
///         Ok(())
///     }
/// }
/// ```
#[diagnostic::on_unimplemented(
    message = "`{Self}` subscribes to `{Item}` but has no handler for it",
    label = "`{Self}` does not implement `OnFold<{Item}>`",
    note = "implement `OnFold<{Item}>` for `{Self}`, or remove `{Item}` from its `type Subscribes = (...);` tuple"
)]
pub trait OnFold<Item: Deliverable>: View {
    /// Folds `entry`, which delivered `value` to `Item`, into the view's state, reading cited artifacts through `env`.
    fn on(
        &mut self,
        entry: &Entry,
        value: Item::Delivered,
        env: &mut ViewEnv,
    ) -> impl Future<Output = Result<(), FaultError>>;
}

/// A [`SubscriptionSet`] whose every item reactor `R` has an [`OnReaction`] handler for, which hands an entry to each
/// of them it matches, in the tuple's order.
pub trait DispatchReaction<R: Reactor>: SubscriptionSet {
    /// Calls `reactor`'s handler of every item `entry` matches, in the tuple's order, stopping at the first fault.
    fn dispatch(
        reactor: &R,
        entry: &Entry,
        env: &mut ReactorEnv<R::Reads, R::Emits, R::Config>,
    ) -> impl Future<Output = Result<(), FaultError>>;
}

impl<R: Reactor> DispatchReaction<R> for () {
    async fn dispatch(_: &R, _: &Entry, _: &mut ReactorEnv<R::Reads, R::Emits, R::Config>) -> Result<(), FaultError> {
        Ok(())
    }
}

/// A [`SubscriptionSet`] whose every item view `V` has an [`OnFold`] handler for, which hands an entry to each of them
/// it matches, in the tuple's order.
pub trait DispatchFold<V: View>: SubscriptionSet {
    /// Calls `view`'s handler of every item `entry` matches, in the tuple's order, stopping at the first fault.
    fn dispatch(view: &mut V, entry: &Entry, env: &mut ViewEnv) -> impl Future<Output = Result<(), FaultError>>;
}

impl<V: View> DispatchFold<V> for () {
    async fn dispatch(_: &mut V, _: &Entry, _: &mut ViewEnv) -> Result<(), FaultError> {
        Ok(())
    }
}

/// Hands `entry` to `reactor`'s [`OnReaction`] handler of every item of its [`Subscribes`](Reactor::Subscribes) it
/// matches, in their declared order: a reactor's [`react`](Reactor::react) in one call (ADR-0065).
///
/// An entry no item matches is handed to none, and the first fault, of a delivery or a handler, ends the dispatch.
pub async fn dispatch_reaction<R: Reactor>(
    reactor: &R,
    entry: &Entry,
    env: &mut ReactorEnv<R::Reads, R::Emits, R::Config>,
) -> Result<(), FaultError>
where
    R::Subscribes: DispatchReaction<R>,
{
    <R::Subscribes as DispatchReaction<R>>::dispatch(reactor, entry, env).await
}

/// Hands `entry` to `view`'s [`OnFold`] handler of every item of its [`Subscribes`](View::Subscribes) it matches, in
/// their declared order: a view's [`fold`](View::fold) in one call (ADR-0065).
///
/// An entry no item matches is handed to none, and the first fault, of a delivery or a handler, ends the dispatch.
pub async fn dispatch_fold<V: View>(view: &mut V, entry: &Entry, env: &mut ViewEnv) -> Result<(), FaultError>
where
    V::Subscribes: DispatchFold<V>,
{
    <V::Subscribes as DispatchFold<V>>::dispatch(view, entry, env).await
}

macro_rules! contract_tuples {
    ($( [$($name:ident $place:literal)*] )*) => {$(
        impl<$($name: SubscriptionItem),*> sealed::SubscriptionSetSealed for ($($name,)*) {}

        impl<$($name: SubscriptionItem),*> SubscriptionSet for ($($name,)*) {
            const SUBSCRIPTIONS: &'static [Subscription] = &[$($name::SUBSCRIPTION),*];
        }

        impl<$($name: View + 'static),*> sealed::ViewSetSealed for ($($name,)*) {}

        impl<$($name: View + 'static),*> ViewSet for ($($name,)*) {
            const VIEWS: &'static [ViewName] = &[$($name::NAME),*];
        }

        impl<$($name: EmissionItem),*> sealed::EmissionSetSealed for ($($name,)*) {}

        impl<$($name: EmissionItem),*> EmissionSet for ($($name,)*) {
            const EMISSIONS: &'static [Emission] = &[$($name::EMISSION),*];
        }

        impl<R: Reactor, $($name: Deliverable),*> DispatchReaction<R> for ($($name,)*)
        where
            $(R: OnReaction<$name>,)*
        {
            async fn dispatch(
                reactor: &R,
                entry: &Entry,
                env: &mut ReactorEnv<R::Reads, R::Emits, R::Config>,
            ) -> Result<(), FaultError> {
                $(
                    if let Some(delivered) = <$name as Deliverable>::deliver(entry, env).await {
                        <R as OnReaction<$name>>::on(reactor, entry, delivered?, env).await?;
                    }
                )*
                Ok(())
            }
        }

        impl<V: View, $($name: Deliverable),*> DispatchFold<V> for ($($name,)*)
        where
            $(V: OnFold<$name>,)*
        {
            async fn dispatch(view: &mut V, entry: &Entry, env: &mut ViewEnv) -> Result<(), FaultError> {
                $(
                    if let Some(delivered) = <$name as Deliverable>::deliver(entry, env).await {
                        <V as OnFold<$name>>::on(view, entry, delivered?, env).await?;
                    }
                )*
                Ok(())
            }
        }

        contract_tuples!(@lists [$($name)*] $($name $place)*);
    )*};
    (@lists $all:tt $($name:ident $place:literal)*) => {$(
        contract_tuples!(@list $all $name $place);
    )*};
    (@list [$($all:ident)*] $name:ident $place:literal) => {
        impl<$($all: View + 'static),*> ListsView<$name, At<$place>> for ($($all,)*) {}
        impl<$($all: EmissionItem),*> ListsEmission<$name, At<$place>> for ($($all,)*) {}
    };
}

contract_tuples! {
    [T0 0]
    [T0 0 T1 1]
    [T0 0 T1 1 T2 2]
    [T0 0 T1 1 T2 2 T3 3]
    [T0 0 T1 1 T2 2 T3 3 T4 4]
    [T0 0 T1 1 T2 2 T3 3 T4 4 T5 5]
    [T0 0 T1 1 T2 2 T3 3 T4 4 T5 5 T6 6]
    [T0 0 T1 1 T2 2 T3 3 T4 4 T5 5 T6 6 T7 7]
    [T0 0 T1 1 T2 2 T3 3 T4 4 T5 5 T6 6 T7 7 T8 8]
    [T0 0 T1 1 T2 2 T3 3 T4 4 T5 5 T6 6 T7 7 T8 8 T9 9]
    [T0 0 T1 1 T2 2 T3 3 T4 4 T5 5 T6 6 T7 7 T8 8 T9 9 T10 10]
    [T0 0 T1 1 T2 2 T3 3 T4 4 T5 5 T6 6 T7 7 T8 8 T9 9 T10 10 T11 11]
    [T0 0 T1 1 T2 2 T3 3 T4 4 T5 5 T6 6 T7 7 T8 8 T9 9 T10 10 T11 11 T12 12]
    [T0 0 T1 1 T2 2 T3 3 T4 4 T5 5 T6 6 T7 7 T8 8 T9 9 T10 10 T11 11 T12 12 T13 13]
    [T0 0 T1 1 T2 2 T3 3 T4 4 T5 5 T6 6 T7 7 T8 8 T9 9 T10 10 T11 11 T12 12 T13 13 T14 14]
    [T0 0 T1 1 T2 2 T3 3 T4 4 T5 5 T6 6 T7 7 T8 8 T9 9 T10 10 T11 11 T12 12 T13 13 T14 14 T15 15]
    [T0 0 T1 1 T2 2 T3 3 T4 4 T5 5 T6 6 T7 7 T8 8 T9 9 T10 10 T11 11 T12 12 T13 13 T14 14 T15 15 T16 16]
    [T0 0 T1 1 T2 2 T3 3 T4 4 T5 5 T6 6 T7 7 T8 8 T9 9 T10 10 T11 11 T12 12 T13 13 T14 14 T15 15 T16 16 T17 17]
    [T0 0 T1 1 T2 2 T3 3 T4 4 T5 5 T6 6 T7 7 T8 8 T9 9 T10 10 T11 11 T12 12 T13 13 T14 14 T15 15 T16 16 T17 17 T18 18]
    [T0 0 T1 1 T2 2 T3 3 T4 4 T5 5 T6 6 T7 7 T8 8 T9 9 T10 10 T11 11 T12 12 T13 13 T14 14 T15 15 T16 16 T17 17 T18 18 T19 19]
    [T0 0 T1 1 T2 2 T3 3 T4 4 T5 5 T6 6 T7 7 T8 8 T9 9 T10 10 T11 11 T12 12 T13 13 T14 14 T15 15 T16 16 T17 17 T18 18 T19 19 T20 20]
    [T0 0 T1 1 T2 2 T3 3 T4 4 T5 5 T6 6 T7 7 T8 8 T9 9 T10 10 T11 11 T12 12 T13 13 T14 14 T15 15 T16 16 T17 17 T18 18 T19 19 T20 20 T21 21]
    [T0 0 T1 1 T2 2 T3 3 T4 4 T5 5 T6 6 T7 7 T8 8 T9 9 T10 10 T11 11 T12 12 T13 13 T14 14 T15 15 T16 16 T17 17 T18 18 T19 19 T20 20 T21 21 T22 22]
    [T0 0 T1 1 T2 2 T3 3 T4 4 T5 5 T6 6 T7 7 T8 8 T9 9 T10 10 T11 11 T12 12 T13 13 T14 14 T15 15 T16 16 T17 17 T18 18 T19 19 T20 20 T21 21 T22 22 T23 23]
}

mod sealed {
    use super::{AnyRequest, Artifact, Event, MovesHead, Request};
    use aethereal_bloomery_journal::Journaled;
    use aethereal_bloomery_program::Program;
    use aethereal_data::{Decode, Kind};

    pub trait SubscriptionItemSealed {}
    pub trait SubscriptionSetSealed {}
    pub trait ViewSetSealed {}
    pub trait EmissionItemSealed {}
    pub trait EmissionSetSealed {}
    pub trait ConfigFormSealed {}

    impl<E: Kind> SubscriptionItemSealed for Event<E> {}
    impl<A: Kind> SubscriptionItemSealed for Artifact<A> {}
    impl SubscriptionSetSealed for () {}
    impl ViewSetSealed for () {}
    impl<E: Kind> EmissionItemSealed for Event<E> {}
    impl<P: Program> EmissionItemSealed for Request<P> {}
    impl EmissionItemSealed for AnyRequest {}
    impl<K: Kind> EmissionItemSealed for MovesHead<K> {}
    impl EmissionSetSealed for () {}
    impl ConfigFormSealed for () {}
    impl<K: Kind + Decode<Journaled>> ConfigFormSealed for (K,) {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exchange::shared;
    use crate::samples::{Note, Notes, Totaled, Totals, entry, staged};
    use crate::{ReactorName, ReactorRun, ReactorStep};
    use aethereal_bloomery_journal::{Blob, Cause, Seq};
    use aethereal_bloomery_program::{ProgramName, ProgramRef};
    use alloc::vec;
    use alloc::vec::Vec;
    use core::pin::pin;
    use core::task::{Context, Poll, Waker};

    /// What a witness was handed, in the order it was handed it.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
    #[kind(name = "test.reactor.seen")]
    enum Seen {
        /// A note's event, and its number.
        Note(u32),
        /// A run's transition, and the result it names.
        Transition(ErasedRef),
        /// A note a run or a reuse produced.
        Artifact(Ref<Note>),
    }

    /// Keeps what each note, transition, and produced note hands it.
    #[derive(Default)]
    struct Witness {
        seen: Vec<Seen>,
    }

    impl View for Witness {
        const NAME: ViewName = ViewName::new("witness");

        type Subscribes = (Event<Note>, Event<Transition>, Artifact<Note>);
        type Query = Totals;
        type Answer = Totaled;

        async fn fold(&mut self, entry: &Entry, env: &mut ViewEnv) -> Result<(), FaultError> {
            dispatch_fold(self, entry, env).await
        }

        fn query(&self, _: &Totals) -> Result<Totaled, FaultError> {
            Ok(Totaled::default())
        }
    }

    impl OnFold<Event<Note>> for Witness {
        async fn on(&mut self, _: &Entry, note: Note, _: &mut ViewEnv) -> Result<(), FaultError> {
            self.seen.push(Seen::Note(note.text));
            Ok(())
        }
    }

    impl OnFold<Event<Transition>> for Witness {
        async fn on(&mut self, _: &Entry, transition: Transition, _: &mut ViewEnv) -> Result<(), FaultError> {
            self.seen.push(Seen::Transition(transition.result));
            Ok(())
        }
    }

    impl OnFold<Artifact<Note>> for Witness {
        async fn on(&mut self, _: &Entry, note: Ref<Note>, _: &mut ViewEnv) -> Result<(), FaultError> {
            self.seen.push(Seen::Artifact(note));
            Ok(())
        }
    }

    /// Emits what each transition and produced note hands it.
    #[derive(Default)]
    struct Echoes;

    impl Reactor for Echoes {
        const NAME: ReactorName = ReactorName::new("echoes");

        type Subscribes = (Event<Transition>, Artifact<Note>);
        type Reads = ();
        type Emits = (Event<Seen>,);
        type Config = ();

        async fn react(&self, entry: &Entry, env: &mut ReactorEnv<Self::Reads, Self::Emits>) -> Result<(), FaultError> {
            dispatch_reaction(self, entry, env).await
        }
    }

    impl OnReaction<Event<Transition>> for Echoes {
        async fn on(
            &self,
            _: &Entry,
            transition: Transition,
            env: &mut ReactorEnv<Self::Reads, Self::Emits>,
        ) -> Result<(), FaultError> {
            Ok(env.emit(&Seen::Transition(transition.result))?)
        }
    }

    impl OnReaction<Artifact<Note>> for Echoes {
        async fn on(
            &self,
            _: &Entry,
            note: Ref<Note>,
            env: &mut ReactorEnv<Self::Reads, Self::Emits>,
        ) -> Result<(), FaultError> {
            Ok(env.emit(&Seen::Artifact(note))?)
        }
    }

    /// What `entry` hands a witness folding it from nothing, through its dispatch alone, which no host filters.
    fn folded(entry: &Entry) -> Result<Vec<Seen>, FaultError> {
        use crate::exchange::{Exchange, take};
        use crate::view::ViewAsk;
        use crate::wire::ViewFoldResume;
        use alloc::collections::BTreeMap;
        use alloc::rc::Rc;
        use core::cell::RefCell;

        let mut witness = Witness::default();
        let exchange = shared();
        let mut env = ViewEnv::new(Rc::clone(&exchange), Rc::new(RefCell::new(BTreeMap::new())));
        let outcome = {
            let mut fold = pin!(dispatch_fold(&mut witness, entry, &mut env));
            loop {
                match fold.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
                    Poll::Ready(outcome) => break outcome,
                    Poll::Pending => match take(&exchange) {
                        Exchange::Asking(ViewAsk::ReadSchema(_)) => {
                            *exchange.borrow_mut() = Exchange::Answered(ViewFoldResume::Schema(None));
                        }
                        _ => panic!("a fold that reads no artifacts finishes without suspending on artifacts"),
                    },
                }
            }
        };

        outcome.map(|()| witness.seen)
    }

    /// The program a run of which is recorded.
    fn program() -> ProgramRef {
        ProgramRef { bundle: staged(&Blob(vec![0])), name: ProgramName::new("double") }
    }

    /// The entry at `seq` of a run that made `result`.
    fn ran(seq: u64, result: ErasedRef) -> Entry {
        let transition = Transition { program: program(), input: staged(&Note { text: 1 }).erase(), result };
        entry(seq, &transition, Cause::Seed)
    }

    /// The entry at `seq` of a reuse of an earlier run's `result`.
    fn reused(seq: u64, result: ErasedRef) -> Entry {
        let memoized =
            Memoized { program: program(), input: staged(&Note { text: 1 }).erase(), result, of: Seq::new(1) };
        entry(seq, &memoized, Cause::Seed)
    }

    #[test]
    fn an_event_is_handed_to_its_handler_decoded() {
        // Catches an event matched by another key, or decoded from other bytes than its entry's payload.
        assert_eq!(folded(&entry(1, &Note { text: 7 }, Cause::Seed)), Ok(vec![Seen::Note(7)]));
    }

    #[test]
    fn a_produced_artifact_is_handed_alike_from_a_run_and_from_a_reuse() {
        // Catches an artifact subscription that misses a cache hit, which records a reuse and no transition, or hands
        // over a reference to something other than the result.
        let note = staged(&Note { text: 3 });
        assert_eq!(folded(&reused(2, note.erase())), Ok(vec![Seen::Artifact(note)]));
        assert_eq!(folded(&ran(2, note.erase())), Ok(vec![Seen::Transition(note.erase()), Seen::Artifact(note)]));
    }

    #[test]
    fn an_entry_two_items_match_is_handed_to_both_in_their_declared_order() {
        // Catches a dispatch that stops at the first item an entry matches, or hands it over in another order than the
        // tuple declares, so a reactor's emissions would depend on something other than its declaration.
        let note = staged(&Note { text: 3 });
        let ReactorStep::Done { batch } = ReactorRun::new().start::<Echoes>(ran(2, note.erase())) else {
            panic!("the reaction finishes, reading nothing");
        };
        let seen = batch.events().iter().map(|event| decode::<Seen>(event.payload())).collect::<Vec<_>>();
        assert_eq!(seen, [Ok(Seen::Transition(note.erase())), Ok(Seen::Artifact(note))]);
    }

    #[test]
    fn an_entry_or_a_produced_artifact_of_another_layout_faults() {
        // Catches a kind matched by its key alone, which would decode the bytes of one layout as another's.
        let mut relaid = entry(1, &Note { text: 7 }, Cause::Seed);
        relaid.kind_id = KindId::of::<Notes>();
        assert!(folded(&relaid).is_err());

        let digest = staged(&Note { text: 3 }).digest();
        let result = ErasedRef::from_parts(Note::KEY, KindId::of::<Notes>(), digest);
        assert!(folded(&reused(2, result)).is_err());
    }

    #[test]
    fn an_event_whose_payload_does_not_decode_faults() {
        // Catches a payload that does not decode handed over as some value, or passed over as though it did not match.
        let mut truncated = entry(1, &Note { text: 7 }, Cause::Seed);
        truncated.payload.clear();
        assert!(folded(&truncated).is_err());
    }

    #[test]
    fn an_entry_no_item_matches_is_handed_to_none() {
        // Catches an entry handed to an item it does not match, or a dispatch that faults on one rather than passing
        // it over: a host hands a view entries matching any of its items, so most match only some.
        let notes = staged(&Notes { notes: Vec::new() });
        assert_eq!(folded(&entry(1, &Notes { notes: Vec::new() }, Cause::Seed)), Ok(vec![]));
        assert_eq!(folded(&reused(2, notes.erase())), Ok(vec![]));
    }
}
