//! `ReactorEnv`: what a reaction reads, queries, stages, and emits through (ADR-0065, §4).

use crate::View;
use crate::exchange::{Ask, Shared, from_bare, read_batch_through, read_through, to_bare};
use crate::wire::{ReactorResume, ReactorStep, ViewQueryCall, ViewQueryReply};
use aethereal_data::{Bare, Decode, DecodeError, Encode, EncodeError, Kind, KindId, KindKey};
use aethereal_mobius_journal::{
    Batch, Blob, Cause, ErasedRef, Head, Journaled, KindSchema, Ref, Seq, StageErasedError,
};
use aethereal_mobius_program::{FaultError, FetchedBatch, Program, ProgramRef, ReadBatch, ReadError, Requested};
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::error::Error;
use core::fmt;
use core::future::Future;
use core::iter;

/// What a reaction's round trip asks its host for.
pub enum ReactorAsk {
    /// These artifacts, read in one round.
    Read(Vec<ErasedRef>),
    /// These queries, asked in one round.
    Query(Vec<ViewQueryCall>),
}

/// A reaction's environment: the batch it stages and emits into, the entry it reacts to, the views it may query, and
/// the way its reads and queries reach its host (ADR-0065).
///
/// A read or a query is a round trip: its future yields a [`ReactorStep::Read`] or a [`ReactorStep::Query`] out of the
/// reaction, and is answered when the reaction is resumed. Each takes the environment mutably, so a reaction has at
/// most one out at a time; [`read_all`](Self::read_all) and [`query_all`](Self::query_all) ask many in one, and
/// [`read_batch`](Self::read_batch) reads artifacts of many kinds in one.
///
/// A reaction may handle artifacts whose Rust types it was not built with, as a reactor that runs another bundle's
/// programs does: it stages one from its plain bytes and its kind's schema with [`stage_erased`](Self::stage_erased),
/// checked as the batch checks it, asks for a run on it with [`request_erased`](Self::request_erased), and reads one
/// back as its plain bytes with [`read_erased`](Self::read_erased), [`read_all_erased`](Self::read_all_erased), or the
/// erased slots of a [`ReadBatch`], over the same round trip a typed read takes.
///
/// Every event it emits is caused by the entry it reacts to, `Cause::Entry(source_seq)`, which its host checks again
/// with [`verify_reaction_output`](crate::verify_reaction_output) before committing it.
///
/// Which views a reaction may query is its host's to enforce, from the [`READS`](crate::Reactor::READS) its bundle's
/// manifest declares, in one place for every module: a query of any view goes out, and one the reactor does not
/// declare fails the reaction with [`UndeclaredView`](crate::ReactorFaultReason::UndeclaredView).
pub struct ReactorEnv {
    batch: Batch,
    source_seq: Seq,
    exchange: Shared<ReactorAsk, ReactorResume>,
}

impl ReactorEnv {
    /// An environment that stages nothing yet, reacting to the entry at `source_seq`, whose round trips go out
    /// through `exchange`.
    pub(crate) fn new(source_seq: Seq, exchange: Shared<ReactorAsk, ReactorResume>) -> Self {
        Self { batch: Batch::new(), source_seq, exchange }
    }

    /// Reads the artifact `reference` names.
    pub fn read<'env, K: Kind + Decode<Journaled> + 'env>(
        &'env mut self,
        reference: Ref<K>,
    ) -> impl Future<Output = Result<K, ReadError>> + use<'env, K> {
        let read = self.read_all(&[reference]);

        async move { read.await.into_iter().next().unwrap_or(Err(ReadError::Unanswered)) }
    }

    /// Reads every artifact in `batch` (possibly of different kinds) in one round trip.
    ///
    /// An empty batch returns immediately without a round trip.
    pub fn read_batch(&mut self, batch: ReadBatch) -> impl Future<Output = FetchedBatch> + use<'_> {
        read_batch_through(&self.exchange, batch, ReactorAsk::Read, |resume| match resume {
            ReactorResume::Artifacts(artifacts) => Some(artifacts),
            ReactorResume::Answers(_) => None,
        })
    }

    /// Reads the artifacts `refs` name, in one round trip, and answers with each in their order.
    pub fn read_all<'env, K: Kind + Decode<Journaled> + 'env>(
        &'env mut self,
        refs: &[Ref<K>],
    ) -> impl Future<Output = Vec<Result<K, ReadError>>> + use<'env, K> {
        read_through(&self.exchange, refs, ReactorAsk::Read, |resume| match resume {
            ReactorResume::Artifacts(artifacts) => Some(artifacts),
            ReactorResume::Answers(_) => None,
        })
    }

    /// Reads the plain bytes of the artifact `reference` names, as the journal keeps them: for an artifact of a kind the
    /// reactor was not built with.
    pub fn read_erased(&mut self, reference: ErasedRef) -> impl Future<Output = Result<Vec<u8>, ReadError>> + use<'_> {
        let read = self.read_all_erased(&[reference]);

        async move { read.await.into_iter().next().unwrap_or(Err(ReadError::Unanswered)) }
    }

    /// Reads the plain bytes of the artifacts `refs` name, in one round trip, and answers with each in their order.
    ///
    /// Nothing to read is answered at once, without a round trip.
    pub fn read_all_erased(
        &mut self,
        refs: &[ErasedRef],
    ) -> impl Future<Output = Vec<Result<Vec<u8>, ReadError>>> + use<'_> {
        let mut batch = ReadBatch::new();
        let slice = batch.add_all_erased(refs);
        let read = self.read_batch(batch);

        async move { read.await.take_all_erased(slice) }
    }

    /// Asks the view `V` `query`, and answers with its answer, as of the entry the reaction reacts to.
    ///
    /// The view must be one the reactor declares in its [`READS`](crate::Reactor::READS): its host fails the reaction
    /// on a query of any other.
    pub fn query<'env, V: View + 'env>(
        &'env mut self,
        query: &V::Query,
    ) -> impl Future<Output = Result<V::Answer, QueryError>> + use<'env, V> {
        let calls = calls::<V>(iter::once(query));
        let answers = self.answers::<V>(calls, 1);

        async move { answers.await.into_iter().next().unwrap_or(Err(QueryError::Unanswered)) }
    }

    /// Asks the view `V` each of `queries`, in one round trip, and answers with each answer in their order.
    pub fn query_all<'env, V: View + 'env>(
        &'env mut self,
        queries: &[V::Query],
    ) -> impl Future<Output = Vec<Result<V::Answer, QueryError>>> + use<'env, V> {
        let calls = calls::<V>(queries.iter());
        self.answers::<V>(calls, queries.len())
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

    /// Emits a [`Requested`] run of the program `P` of the bundle `bundle` on `input`.
    pub fn request<P: Program>(&mut self, bundle: Ref<Blob>, input: Ref<P::Input>) -> Result<(), EncodeError> {
        self.emit(&Requested::for_program::<P>(bundle, input))
    }

    /// Emits a [`Requested`] run of `program` on `input`, for a program whose kinds the reactor was not built with.
    pub fn request_erased(&mut self, program: ProgramRef, input: ErasedRef) -> Result<(), EncodeError> {
        self.emit(&Requested { program, input })
    }

    /// Emits the move of `head` to `to`.
    pub fn move_head<K: Kind>(&mut self, head: Head<K>, to: Ref<K>) -> Result<(), EncodeError> {
        self.emit(&head.move_to(to).into_event())
    }

    /// Emits `event`, caused by the entry the reaction reacts to.
    pub fn emit<K: Kind + Encode<Journaled>>(&mut self, event: &K) -> Result<(), EncodeError> {
        self.batch.event(event, Cause::Entry(self.source_seq))
    }

    /// The step a reaction that ended with `outcome` yields: what it staged and emitted, or what failed.
    pub(crate) fn finish(self, outcome: Result<(), FaultError>) -> ReactorStep {
        match outcome {
            Ok(()) => ReactorStep::Done { batch: self.batch },
            Err(error) => ReactorStep::Fault(error.detail().into()),
        }
    }

    /// The answers `V` gives `count` queries, asked by `calls` in one round trip: each the error `calls` was refused
    /// with, when it was.
    fn answers<'env, V: View + 'env>(
        &'env mut self,
        calls: Result<Vec<ViewQueryCall>, QueryError>,
        count: usize,
    ) -> impl Future<Output = Vec<Result<V::Answer, QueryError>>> + use<'env, V> {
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
    Faulted(String),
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
        Self::new(error.to_string())
    }
}
