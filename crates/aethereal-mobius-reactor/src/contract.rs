//! Typed tuple contracts for [`View`](crate::View) subscriptions and [`Reactor`](crate::Reactor) subscriptions,
//! view reads, emissions, and static deployment configuration (ADR-0065).
//!
//! Each contract is expressed as a plain Rust tuple of marker or domain types — `()` for none, `(A,)` for one,
//! `(A, B)` for two, up to 16 elements — so declarations are written once, serialized into bundle manifests, and
//! enforced both at typecheck time on [`ReactorEnv`](crate::ReactorEnv) and at runtime by the host.

use crate::section::Described;
use crate::{View, ViewName};
use aethereal_data::constant::same_text;
use aethereal_data::{Decode, IntoKinds, Kind, KindId, KindKey, Plain};
use aethereal_mobius_journal::{Entry, ErasedRef, Journaled, KindSchema, Ref};
use aethereal_mobius_program::{FaultError, Memoized, Program, ProgramName, Transition, decode};
use alloc::format;
use core::fmt;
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

/// Emits a [`Requested`](aethereal_mobius_program::Requested) run of program `P`, recording its name, input kind, and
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

/// Emits [`Requested`](aethereal_mobius_program::Requested) runs for programs chosen dynamically at runtime through
/// [`ReactorEnv::request_erased`](crate::ReactorEnv::request_erased) (ADR-0065).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AnyRequest;

/// Emits a [`HeadMoved`](aethereal_mobius_journal::HeadMoved) event moving a head whose target artifact has kind `K`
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
#[kind(name = "mobius.reactor.subscription")]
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
#[kind(name = "mobius.reactor.emission")]
pub enum Emission {
    /// Emits a journal event of this kind key.
    Event(KindKey),
    /// Emits a [`Requested`](aethereal_mobius_program::Requested) run for `program` taking `input` and producing
    /// `result`.
    Request {
        /// The program requested.
        program: ProgramName,
        /// The input artifact's kind key.
        input: KindKey,
        /// The result artifact's kind key.
        result: KindKey,
    },
    /// Emits a [`Requested`](aethereal_mobius_program::Requested) run for a program chosen at runtime.
    AnyRequest,
    /// Emits a [`HeadMoved`](aethereal_mobius_journal::HeadMoved) event targeting an artifact of this kind key.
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

    /// Compile-time kind description written into the `mobius.reactors` section, or `None` for `()`.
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
        Err(FaultError::new("this reactor declares no config"))
    }
}

impl<K: Kind + Decode<Journaled> + 'static> ConfigForm for (K,) {
    type Value = K;
    const DESCRIBED: Option<Described> = Some(Described::of::<K>());

    fn schema() -> Option<KindSchema> {
        Some(KindSchema::of::<K>())
    }

    fn decode_empty() -> Result<K, FaultError> {
        Err(FaultError::new("reactor config artifact is missing"))
    }

    fn decode_bytes(bytes: &[u8]) -> Result<K, FaultError> {
        decode::<K>(bytes).map_err(|error| FaultError::new(format!("reactor config does not decode: {error}")))
    }
}

/// What a reactor declares as its static configuration: `()` for none, or any `K: Kind + Decode<Journaled> + 'static`
/// (resolved through `aethereal_data::IntoKinds`).
pub trait ConfigSpec: IntoKinds<Kinds: ConfigForm> + 'static {}

impl<T: IntoKinds<Kinds: ConfigForm> + 'static> ConfigSpec for T {}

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
}

mod sealed {
    use super::{AnyRequest, Artifact, Event, MovesHead, Request};
    use aethereal_data::{Decode, Kind};
    use aethereal_mobius_journal::Journaled;
    use aethereal_mobius_program::Program;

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
