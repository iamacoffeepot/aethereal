//! `ReactorEnv`: what a reaction reads, queries, stages, and emits through, gated by its declared `Reads`, `Emits`,
//! and `Config` types (ADR-0065, §4).

use crate::exchange::{Ask, Shared, from_bare, read_batch_through, read_through, to_bare};
use crate::wire::{ReactorResume, ReactorStep, ViewQueryCall, ViewQueryReply};
use crate::{
    AnyRequest, ConfigForm, ConfigSpec, EmissionSet, Event, ListsEmission, ListsView, MovesHead, Request, SchemaLookup,
    View, ViewSet,
};
use aethereal_bloomery_journal::{
    Batch, Blob, Cause, ErasedRef, Head, Journaled, KindSchema, Ref, Seq, StageErasedError,
};
use aethereal_bloomery_program::{FaultError, FetchedBatch, Program, ProgramRef, ReadBatch, ReadError, Requested};
use aethereal_data::{Bare, Decode, DecodeError, Encode, EncodeError, Kind, KindId, KindKey, SchemaNodes, Str, text};
use alloc::vec::Vec;
use core::error::Error;
use core::fmt;
use core::future::Future;
use core::iter;
use core::marker::PhantomData;

/// What a reaction's round trip asks its host for.
pub enum ReactorAsk {
    /// These artifacts, read in one round.
    Read(Vec<ErasedRef>),
    /// These queries, asked in one round.
    Query(Vec<ViewQueryCall>),
    /// The stored schema of a prior-layout `KindId`.
    ReadSchema(KindId),
}

/// A reaction's environment: the batch it stages and emits into, the entry it reacts to, the views it may query, its
/// pre-fetched static configuration, and the way its reads and queries reach its host (ADR-0065).
///
/// `Reads`, `Emits`, and `Config` come from the [`Reactor`](crate::Reactor) trait: querying a view not listed in
/// `Reads` or emitting an event, program request, or head move not listed in `Emits` fails to build:
///
/// ```compile_fail,E0277
/// use aethereal_data::Plain;
/// use aethereal_bloomery_journal::Entry;
/// use aethereal_bloomery_program::FaultError;
/// use aethereal_bloomery_reactor::{Queries, ReactorEnv, View, ViewEnv, ViewName};
///
/// #[derive(Plain)]
/// #[kind(name = "example.env.q")]
/// struct Q;
///
/// #[derive(Default)]
/// struct V;
/// impl View for V {
///     const NAME: ViewName = ViewName::new("v");
///     type Subscribes = ();
///     type Query = Q;
///     type Answer = Q;
///     async fn fold(&mut self, _: &Entry, _: &mut ViewEnv) -> Result<(), FaultError> { Ok(()) }
///     fn query(&self, _: &Q) -> Result<Q, FaultError> { Ok(Q) }
/// }
///
/// async fn undeclared_query(env: &mut ReactorEnv) -> Result<Q, FaultError> {
///     Ok(env.query::<V>(&Q).await?)
/// }
/// ```
///
/// ```compile_fail,E0277
/// use aethereal_data::Plain;
/// use aethereal_bloomery_program::FaultError;
/// use aethereal_bloomery_reactor::ReactorEnv;
///
/// #[derive(Plain)]
/// #[kind(name = "example.env.ev")]
/// struct Ev;
///
/// fn undeclared_emit(env: &mut ReactorEnv) -> Result<(), FaultError> {
///     Ok(env.emit(&Ev)?)
/// }
/// ```
///
/// ```compile_fail,E0277
/// use aethereal_data::Plain;
/// use aethereal_bloomery_journal::{Blob, Ref};
/// use aethereal_bloomery_program::{Env, FaultError, Program, ProgramName, Pure};
/// use aethereal_bloomery_reactor::{ReactorEnv, Requests};
///
/// #[derive(Plain)]
/// #[kind(name = "example.env.n")]
/// struct N;
///
/// #[derive(Default)]
/// struct P;
/// impl Program for P {
///     const NAME: ProgramName = ProgramName::new("p");
///     type Mode = Pure;
///     type Input = N;
///     type Result = N;
///     async fn run(&self, _: &N, _: &mut Env) -> Result<N, FaultError> { Ok(N) }
/// }
///
/// fn undeclared_request(env: &mut ReactorEnv, b: Ref<Blob>, n: Ref<N>) -> Result<(), FaultError> {
///     Ok(env.request::<P>(b, n)?)
/// }
/// ```
///
/// ```compile_fail,E0277
/// use aethereal_data::Plain;
/// use aethereal_bloomery_journal::{Head, Ref};
/// use aethereal_bloomery_program::FaultError;
/// use aethereal_bloomery_reactor::ReactorEnv;
///
/// #[derive(Plain)]
/// #[kind(name = "example.env.h")]
/// struct H;
///
/// fn undeclared_head(env: &mut ReactorEnv, head: Head<H>, target: Ref<H>) -> Result<(), FaultError> {
///     Ok(env.move_head(head, target)?)
/// }
/// ```
///
/// ```compile_fail,E0277
/// use aethereal_bloomery_journal::ErasedRef;
/// use aethereal_bloomery_program::{FaultError, ProgramRef};
/// use aethereal_bloomery_reactor::ReactorEnv;
///
/// fn undeclared_dynamic(env: &mut ReactorEnv, prog: ProgramRef, input: ErasedRef) -> Result<(), FaultError> {
///     Ok(env.request_erased(prog, input)?)
/// }
/// ```
///
/// Every event it emits is caused by the entry it reacts to, `Cause::Entry(source_seq)`, which its host checks again
/// with [`verify_reaction_output`](crate::verify_reaction_output) before committing it.
pub struct ReactorEnv<Reads: ViewSet = (), Emits: EmissionSet = (), Config: ConfigSpec = ()> {
    batch: Batch,
    source_seq: Seq,
    config: <Config::Kinds as ConfigForm>::Value,
    exchange: Shared<ReactorAsk, ReactorResume>,
    contract: PhantomData<fn() -> (Reads, Emits)>,
}

impl<Reads: ViewSet, Emits: EmissionSet, Config: ConfigSpec> ReactorEnv<Reads, Emits, Config> {
    /// An environment that stages nothing yet, reacting to the entry at `source_seq`, holding the decoded `config`,
    /// whose round trips go out through `exchange`.
    pub(crate) fn new(
        source_seq: Seq,
        config: <Config::Kinds as ConfigForm>::Value,
        exchange: Shared<ReactorAsk, ReactorResume>,
    ) -> Self {
        Self { batch: Batch::new(), source_seq, config, exchange, contract: PhantomData }
    }

    /// Reads the stored schema of `kind_id` from the journal so a prior-layout entry can migrate.
    pub async fn read_schema(&mut self, kind_id: KindId) -> Option<SchemaNodes> {
        let resumed = Ask::new(&self.exchange, ReactorAsk::ReadSchema(kind_id)).await;
        match resumed {
            ReactorResume::Schema(schema) => schema,
            ReactorResume::Artifacts(_) | ReactorResume::Answers(_) => None,
        }
    }

    /// The static deployment configuration pre-fetched once at deploy time from
    /// [`ReactorRef::config`](crate::ReactorRef::config).
    #[must_use]
    pub const fn config(&self) -> &<Config::Kinds as ConfigForm>::Value {
        &self.config
    }

    /// Reads the artifact `reference` names.
    pub fn read<'env, K: Kind + Decode<Journaled> + 'env>(
        &'env mut self,
        reference: Ref<K>,
    ) -> impl Future<Output = Result<K, ReadError>> + use<'env, K, Reads, Emits, Config> {
        let read = self.read_all(&[reference]);

        async move { read.await.into_iter().next().unwrap_or(Err(ReadError::Unanswered)) }
    }

    /// Reads every artifact in `batch` (possibly of different kinds) in one round trip.
    ///
    /// An empty batch returns immediately without a round trip.
    pub fn read_batch(
        &mut self,
        batch: ReadBatch,
    ) -> impl Future<Output = FetchedBatch> + use<'_, Reads, Emits, Config> {
        read_batch_through(&self.exchange, batch, ReactorAsk::Read, |resume| match resume {
            ReactorResume::Artifacts(artifacts) => Some(artifacts),
            ReactorResume::Answers(_) | ReactorResume::Schema(_) => None,
        })
    }

    /// Reads the artifacts `refs` name, in one round trip, and answers with each in their order.
    pub fn read_all<'env, K: Kind + Decode<Journaled> + 'env>(
        &'env mut self,
        refs: &[Ref<K>],
    ) -> impl Future<Output = Vec<Result<K, ReadError>>> + use<'env, K, Reads, Emits, Config> {
        read_through(&self.exchange, refs, ReactorAsk::Read, |resume| match resume {
            ReactorResume::Artifacts(artifacts) => Some(artifacts),
            ReactorResume::Answers(_) | ReactorResume::Schema(_) => None,
        })
    }

    /// Reads the plain bytes of the artifact `reference` names, as the journal keeps them: for an artifact of a kind the
    /// reactor was not built with.
    pub fn read_erased(
        &mut self,
        reference: ErasedRef,
    ) -> impl Future<Output = Result<Vec<u8>, ReadError>> + use<'_, Reads, Emits, Config> {
        let read = self.read_all_erased(&[reference]);

        async move { read.await.into_iter().next().unwrap_or(Err(ReadError::Unanswered)) }
    }

    /// Reads the plain bytes of the artifacts `refs` name, in one round trip, and answers with each in their order.
    ///
    /// Nothing to read is answered at once, without a round trip.
    pub fn read_all_erased(
        &mut self,
        refs: &[ErasedRef],
    ) -> impl Future<Output = Vec<Result<Vec<u8>, ReadError>>> + use<'_, Reads, Emits, Config> {
        let mut batch = ReadBatch::new();
        let slice = batch.add_all_erased(refs);
        let read = self.read_batch(batch);

        async move { read.await.take_all_erased(slice) }
    }

    /// Stages `value` as an artifact, and answers with the reference to it, for an event it emits to cite: one no
    /// event reaches fails the reaction.
    pub fn stage<K: Kind + Encode<Journaled>>(&mut self, value: &K) -> Result<Ref<K>, EncodeError> {
        self.batch.stage(value)
    }

    /// Stages `payload`, the plain bytes of a value of the kind `schema` describes, as an artifact citing `citations`,
    /// and answers with the reference to it, for an event it emits to cite: one no event reaches fails the reaction.
    /// What a reaction stages of a kind it was not built with, as the input of a program it asks for with
    /// [`request_erased`](Self::request_erased); the batch checks it as [`Batch::stage_erased`] does.
    pub fn stage_erased(
        &mut self,
        schema: KindSchema,
        payload: Vec<u8>,
        citations: Vec<ErasedRef>,
    ) -> Result<ErasedRef, StageErasedError> {
        self.batch.stage_erased(schema, payload, citations)
    }

    /// Emits a [`Requested`] run of `program` on `input`, for a program whose kinds the reactor was not built with.
    ///
    /// [`AnyRequest`] must be listed in this reactor's [`Emits`](crate::Reactor::Emits) tuple.
    pub fn request_erased<I>(&mut self, program: ProgramRef, input: ErasedRef) -> Result<(), EncodeError>
    where
        Emits: ListsEmission<AnyRequest, I>,
    {
        self.batch.event(&Requested { program, input }, Cause::Entry(self.source_seq))
    }

    /// Emits the move of `head` to `to`.
    ///
    /// `MovesHead<K>` must be listed in this reactor's [`Emits`](crate::Reactor::Emits) tuple.
    pub fn move_head<K: Kind + 'static, I>(&mut self, head: Head<K>, to: Ref<K>) -> Result<(), EncodeError>
    where
        Emits: ListsEmission<MovesHead<K>, I>,
    {
        self.batch.event(&head.move_to(to).into_event(), Cause::Entry(self.source_seq))
    }

    /// Emits `event`, caused by the entry the reaction reacts to.
    ///
    /// `Event<K>` must be listed in this reactor's [`Emits`](crate::Reactor::Emits) tuple.
    pub fn emit<K: Kind + Encode<Journaled> + 'static, I>(&mut self, event: &K) -> Result<(), EncodeError>
    where
        Emits: ListsEmission<Event<K>, I>,
    {
        self.batch.event(event, Cause::Entry(self.source_seq))
    }

    /// The step a reaction that ended with `outcome` yields: what it staged and emitted, or what failed.
    pub(crate) fn finish(self, outcome: Result<(), FaultError>) -> ReactorStep {
        match outcome {
            Ok(()) => ReactorStep::Done { batch: self.batch },
            Err(error) => ReactorStep::Fault(error.detail().clone()),
        }
    }

    /// The answers `V` gives `count` queries, asked by `calls` in one round trip: each the error `calls` was refused
    /// with, when it was.
    fn answers<'env, V: View + 'env>(
        &'env mut self,
        calls: Result<Vec<ViewQueryCall>, QueryError>,
        count: usize,
    ) -> impl Future<Output = Vec<Result<V::Answer, QueryError>>> + use<'env, V, Reads, Emits, Config> {
        // Nothing to ask is answered at once, without a round trip.
        let ask = calls.map(|calls| (!calls.is_empty()).then(|| Ask::new(&self.exchange, ReactorAsk::Query(calls))));

        async move {
            let unanswered = || (0..count).map(|_| Err(QueryError::Unanswered)).collect();
            let resumed = match ask {
                Ok(Some(ask)) => ask.await,
                Ok(None) => return Vec::new(),
                Err(error) => return (0..count).map(|_| Err(error.clone())).collect(),
            };
            let ReactorResume::Answers(replies) = resumed else {
                return unanswered();
            };
            if replies.len() != count {
                return unanswered();
            }

            replies.iter().map(answer::<V::Answer>).collect()
        }
    }
}

/// Queries a shared view declared in a reactor's [`Reads`](crate::Reactor::Reads) tuple at place `I`, which the
/// compiler infers (ADR-0065).
///
/// A trait so `I` is inferred while the view type is named at the call site, `env.query::<MyView>(&q).await?`: bring
/// it into scope with `use aethereal_bloomery_reactor::Queries`.
pub trait Queries<I> {
    /// The views this environment may query.
    type Reads: ViewSet;

    /// Asks the view `V` `query`, and answers with its answer, as of the entry the reaction reacts to.
    ///
    /// `V` must be listed in this reactor's [`Reads`](crate::Reactor::Reads) tuple; querying any other view fails to
    /// build.
    fn query<'env, V: View + 'env>(
        &'env mut self,
        query: &V::Query,
    ) -> impl Future<Output = Result<V::Answer, QueryError>> + use<'env, Self, V, I>
    where
        Self::Reads: ListsView<V, I>;

    /// Asks the view `V` each of `queries`, in one round trip, and answers with each answer in their order.
    ///
    /// `V` must be listed in this reactor's [`Reads`](crate::Reactor::Reads) tuple.
    fn query_all<'env, V: View + 'env>(
        &'env mut self,
        queries: &[V::Query],
    ) -> impl Future<Output = Vec<Result<V::Answer, QueryError>>> + use<'env, Self, V, I>
    where
        Self::Reads: ListsView<V, I>;
}

impl<Reads: ViewSet, Emits: EmissionSet, Config: ConfigSpec, I> Queries<I> for ReactorEnv<Reads, Emits, Config> {
    type Reads = Reads;

    fn query<'env, V: View + 'env>(
        &'env mut self,
        query: &V::Query,
    ) -> impl Future<Output = Result<V::Answer, QueryError>> + use<'env, Reads, Emits, Config, V, I>
    where
        Reads: ListsView<V, I>,
    {
        let calls = calls::<V>(iter::once(query));
        let answers = self.answers::<V>(calls, 1);

        async move { answers.await.into_iter().next().unwrap_or(Err(QueryError::Unanswered)) }
    }

    fn query_all<'env, V: View + 'env>(
        &'env mut self,
        queries: &[V::Query],
    ) -> impl Future<Output = Vec<Result<V::Answer, QueryError>>> + use<'env, Reads, Emits, Config, V, I>
    where
        Reads: ListsView<V, I>,
    {
        let calls = calls::<V>(queries.iter());
        self.answers::<V>(calls, queries.len())
    }
}

/// Emits a typed [`Requested`] run declared in a reactor's [`Emits`](crate::Reactor::Emits) tuple at place `I`, which
/// the compiler infers (ADR-0065).
///
/// A trait so `I` is inferred while the program type is named at the call site, `env.request::<MyProgram>(b, i)?`:
/// bring it into scope with `use aethereal_bloomery_reactor::Requests`.
pub trait Requests<I> {
    /// The emissions this environment may emit.
    type Emits: EmissionSet;

    /// Emits a [`Requested`] run of the program `P` of the bundle `bundle` on `input`.
    ///
    /// `Request<P>` must be listed in this reactor's [`Emits`](crate::Reactor::Emits) tuple.
    ///
    /// # Errors
    ///
    /// Returns an [`EncodeError`] if the request event fails to encode.
    fn request<P: Program + 'static>(&mut self, bundle: Ref<Blob>, input: Ref<P::Input>) -> Result<(), EncodeError>
    where
        Self::Emits: ListsEmission<Request<P>, I>;
}

impl<Reads: ViewSet, Emits: EmissionSet, Config: ConfigSpec, I> Requests<I> for ReactorEnv<Reads, Emits, Config> {
    type Emits = Emits;

    fn request<P: Program + 'static>(&mut self, bundle: Ref<Blob>, input: Ref<P::Input>) -> Result<(), EncodeError>
    where
        Emits: ListsEmission<Request<P>, I>,
    {
        self.batch.event(&Requested::for_program::<P>(bundle, input), Cause::Entry(self.source_seq))
    }
}

/// The calls asking `V` each of `queries`: refused when one does not encode.
fn calls<'query, V: View + 'query>(
    queries: impl Iterator<Item = &'query V::Query>,
) -> Result<Vec<ViewQueryCall>, QueryError> {
    queries
        .map(|query| {
            let payload = to_bare(query)?;
            Ok(ViewQueryCall { view: V::NAME, kind_key: V::Query::KEY, kind_id: KindId::of::<V::Query>(), payload })
        })
        .collect::<Result<_, EncodeError>>()
        .map_err(QueryError::Encode)
}

/// The `A` that `reply` answers with, when it is of `A`'s kind, by its key and id, and its bytes read as one in full.
fn answer<A: Kind + Decode<Bare>>(reply: &ViewQueryReply) -> Result<A, QueryError> {
    let (kind_key, kind_id, payload) = match reply {
        ViewQueryReply::Answer { kind_key, kind_id, payload } => (*kind_key, *kind_id, payload),
        ViewQueryReply::Fault(detail) => return Err(QueryError::Faulted(detail.clone())),
    };
    let is_key = kind_key == A::KEY;
    let is_id = kind_id == KindId::of::<A>();
    if !(is_key && is_id) {
        return Err(QueryError::AnswerKind { kind_key, kind_id });
    }

    from_bare(payload).map_err(QueryError::Decode)
}

/// Why a query did not answer with the view's answer (ADR-0065).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QueryError {
    /// The query does not encode.
    Encode(EncodeError),
    /// The view did not answer, and why.
    Faulted(Str),
    /// The answer is of another kind than the view's.
    AnswerKind {
        /// The key of the answer's kind.
        kind_key: KindKey,
        /// The id of the answer's kind.
        kind_id: KindId,
    },
    /// The answer's bytes do not read as the view's answer kind.
    Decode(DecodeError),
    /// The reaction was resumed with something other than the answers it asked for.
    Unanswered,
}

impl fmt::Display for QueryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Encode(error) => write!(f, "the query does not encode: {error}"),
            Self::Faulted(detail) => write!(f, "the view did not answer: {detail}"),
            Self::AnswerKind { kind_key, .. } => write!(f, "the view answered with a reply of kind {kind_key:?}"),
            Self::Decode(error) => write!(f, "the view's answer does not read: {error}"),
            Self::Unanswered => f.write_str("the reaction was not resumed with the answers it asked for"),
        }
    }
}

impl Error for QueryError {}

impl From<QueryError> for FaultError {
    fn from(error: QueryError) -> Self {
        Self::new(text!("{error}"))
    }
}

impl<Reads: ViewSet, Emits: EmissionSet, Config: ConfigSpec> SchemaLookup for ReactorEnv<Reads, Emits, Config> {
    async fn read_schema(&mut self, kind_id: KindId) -> Option<SchemaNodes> {
        Self::read_schema(self, kind_id).await
    }
}
