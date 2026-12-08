//! `Env`: what a running program reads through and stages into, and, sampled, calls on effects through (ADR-0064, §4,
//! §7).

use crate::run::{Ask, Exchange, Wants};
use crate::{FaultError, FetchedBatch, ProgramMode, Pure, ReadBatch, ResumeInput, Step};
use aethereal_bloomery_journal::framing::BYTES_PER_WRITTEN;
use aethereal_bloomery_journal::{Batch, ErasedRef, Journaled, Ref};
use aethereal_data::{Budget, Decode, DecodeError, Encode, EncodeError, Kind, Reader};
use alloc::rc::Rc;
use alloc::vec::Vec;
use core::cell::RefCell;
use core::error::Error;
use core::fmt;
use core::future::Future;
use core::marker::PhantomData;

/// A run's environment: the batch it stages into, and the way its reads reach its host (ADR-0064).
///
/// A read is a round trip: its future yields a [`Step::Read`] out of the run, and is answered when the run is resumed.
/// Reading takes the environment mutably, so a run has at most one read out at a time.
///
/// Its mode `M` is its program's: every environment reads and stages, and only a [`Sampled`](crate::Sampled) one calls
/// on effects, through [`effect`](Env::effect), [`now`](Env::now), and [`sleep_until`](Env::sleep_until). A pure
/// program that asks for one does not build:
///
/// ```compile_fail
/// use aethereal_bloomery_program::{Env, EffectError};
///
/// async fn sample(env: &mut Env) -> Result<u64, EffectError> {
///     env.now().await
/// }
/// ```
///
/// ```compile_fail
/// use aethereal_bloomery_program::{Env, EffectError, Pure};
///
/// async fn wait(env: &mut Env<Pure>) -> Result<u64, EffectError> {
///     env.sleep_until(1_000).await
/// }
/// ```
///
/// ```compile_fail
/// use aethereal_bloomery_program::{ClockNow, ClockTime, Env, EffectError};
///
/// async fn ask(env: &mut Env) -> Result<ClockTime, EffectError> {
///     env.effect::<ClockNow>(&ClockNow).await
/// }
/// ```
///
/// A sampled program calling an effect it did not declare in `Sampled<Effects>` does not build either:
///
/// ```compile_fail,E0277
/// use aethereal_bloomery_program::{EffectError, Env, Sampled};
///
/// async fn undeclared_now(env: &mut Env<Sampled>) -> Result<u64, EffectError> {
///     env.now().await
/// }
/// ```
///
/// ```compile_fail,E0277
/// use aethereal_bloomery_program::{ClockNow, EffectError, Env, Sampled};
///
/// async fn undeclared_sleep(env: &mut Env<Sampled<(ClockNow,)>>) -> Result<u64, EffectError> {
///     env.sleep_until(1_000).await
/// }
/// ```
///
/// A sampled program declaring the effects it calls builds:
///
/// ```rust
/// use aethereal_bloomery_program::{ClockNow, ClockTime, ClockUntil, EffectError, Env, Sampled};
///
/// async fn ask(env: &mut Env<Sampled<(ClockNow, ClockUntil)>>) -> Result<(ClockTime, u64), EffectError> {
///     let time = env.effect::<ClockNow, _>(&ClockNow).await?;
///     let woke = env.sleep_until(time.millis + 10).await?;
///     Ok((time, woke))
/// }
/// ```
pub struct Env<M: ProgramMode = Pure> {
    batch: Batch,
    exchange: Rc<RefCell<Exchange>>,
    mode: PhantomData<fn() -> M>,
}

impl<M: ProgramMode> Env<M> {
    /// An environment that stages nothing yet, whose reads go out through `exchange`.
    pub(crate) fn new(exchange: Rc<RefCell<Exchange>>) -> Self {
        Self { batch: Batch::new(), exchange, mode: PhantomData }
    }

    /// A round trip through the run's exchange for what `wants` asks.
    pub(crate) fn ask(&self, wants: Wants) -> Ask {
        Ask::new(Rc::clone(&self.exchange), wants)
    }

    /// Stages `value` as an artifact, and answers with the reference to it, for the result or another artifact to
    /// cite: one the result does not reach fails the run.
    pub fn stage<K: Kind + Encode<Journaled>>(&mut self, value: &K) -> Result<Ref<K>, EncodeError> {
        self.batch.stage(value)
    }

    /// Reads the artifact `reference` names.
    ///
    /// The read holds the environment until it is answered, so a run has one read out at a time.
    pub fn read<'env, K: Kind + Decode<Journaled> + 'env>(
        &'env mut self,
        reference: Ref<K>,
    ) -> impl Future<Output = Result<K, ReadError>> + use<'env, K, M> {
        let read = self.read_all(&[reference]);

        async move { read.await.into_iter().next().unwrap_or(Err(ReadError::Unanswered)) }
    }

    /// Reads every artifact in `batch` (possibly of different kinds) in one round trip.
    ///
    /// An empty batch returns immediately without a round trip. The read holds the environment until it is answered,
    /// so a run has one read out at a time.
    pub fn read_batch(&mut self, batch: ReadBatch) -> impl Future<Output = FetchedBatch> + use<'_, M> {
        let refs = batch.into_refs();
        let expected = refs.len();
        let ask = (!refs.is_empty()).then(|| self.ask(Wants::Read(refs)));

        async move {
            let artifacts = match ask {
                Some(ask) => match ask.await {
                    ResumeInput::Artifacts(artifacts) => Some(artifacts),
                    ResumeInput::EffectReply(_) => None,
                },
                None => Some(Vec::new()),
            };

            FetchedBatch::from_answered(expected, artifacts)
        }
    }

    /// Reads the artifacts `refs` name, in one round trip, and answers with each in their order.
    ///
    /// The read holds the environment until it is answered, so a run has one read out at a time.
    pub fn read_all<'env, K: Kind + Decode<Journaled> + 'env>(
        &'env mut self,
        refs: &[Ref<K>],
    ) -> impl Future<Output = Vec<Result<K, ReadError>>> + use<'env, K, M> {
        let refs = refs.to_vec();
        let ask = self.ask(Wants::Read(refs.iter().map(|reference| reference.erase()).collect()));

        async move {
            let ResumeInput::Artifacts(artifacts) = ask.await else {
                return refs.iter().map(|_| Err(ReadError::Unanswered)).collect();
            };
            if artifacts.len() != refs.len() {
                return refs.iter().map(|_| Err(ReadError::Unanswered)).collect();
            }

            refs.into_iter().zip(artifacts).map(|(reference, payload)| read_one(reference, payload)).collect()
        }
    }

    /// The step a run that ended with `outcome` yields: its result staged last, with what it staged, or what failed.
    pub(crate) fn finish<K: Kind + Encode<Journaled>>(mut self, outcome: Result<K, FaultError>) -> Step {
        let staged = outcome.and_then(|result| Ok(self.batch.stage(&result)?));
        match staged {
            Ok(result) => Step::Done { result: result.erase(), batch: self.batch },
            Err(error) => Step::Fault(error.detail().clone()),
        }
    }
}

/// The `K` that `payload`, the plain bytes handed in for `reference`, holds: the journal checked them against the
/// reference as it fetched them.
fn read_one<K: Kind + Decode<Journaled>>(reference: Ref<K>, payload: Option<Vec<u8>>) -> Result<K, ReadError> {
    let erased = reference.erase();
    let payload = payload.ok_or(ReadError::Missing(erased))?;

    decode(&payload).map_err(|error| ReadError::Decode { reference: erased, error })
}

/// The `K` that the plain bytes `payload` hold, read at [`Journaled`] as they were written, within the budget a value
/// read back from its bytes is allowed.
pub fn decode<K: Decode<Journaled>>(payload: &[u8]) -> Result<K, DecodeError> {
    let mut budget = Budget::new(payload.len().saturating_mul(BYTES_PER_WRITTEN));
    let mut reader = Reader::<Journaled>::new(payload, &mut budget, ());
    let value = K::decode(&mut reader)?;
    let trailing = reader.input().len();
    if trailing != 0 {
        return Err(DecodeError::TrailingBytes { count: trailing });
    }

    Ok(value)
}

/// Why a read did not give the artifact it named (ADR-0064).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadError {
    /// The journal does not hold it.
    Missing(ErasedRef),
    /// Its bytes do not read as its kind.
    Decode {
        /// The artifact read.
        reference: ErasedRef,
        /// Why its bytes do not read.
        error: DecodeError,
    },
    /// The run was resumed with something other than the artifacts it asked for.
    Unanswered,
}

impl fmt::Display for ReadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing(reference) => write!(f, "artifact {} is not in the journal", reference.digest()),
            Self::Decode { reference, error } => write!(f, "artifact {} does not read: {error}", reference.digest()),
            Self::Unanswered => f.write_str("the run was not resumed with the artifacts it read"),
        }
    }
}

impl Error for ReadError {}
