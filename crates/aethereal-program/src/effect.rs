//! Effects: what a sampled program asks its host for, typed as a request and its reply, and the driver's own clock
//! among them (ADR-0064, §7).
//!
//! An effect crosses the module's boundary as an [`EffectCall`], its request's kind and plain bytes, and is answered
//! with an [`EffectResult`], its reply's. Its host mediates it: a driver answers the [`Clock`](ClockNow)'s itself, and
//! relays any other to the actor that registered for its kind.

use crate::run::Wants;
use crate::{EffectCall, EffectResult, Env, FaultError, ResumeInput, Sampled};
use aethereal_data::Writer;
use aethereal_data::{Bare, Budget, Decode, DecodeError, Encode, EncodeError, Kind, KindId, KindKey, Plain, Reader};
use aethereal_journal::framing::BYTES_PER_WRITTEN;
use alloc::string::ToString;
use core::error::Error;
use core::fmt;
use core::future::Future;

/// An effect a sampled program asks its host for: a request of one kind, answered with a reply of another (ADR-0064).
///
/// Each crosses the module's boundary as its kind's key and id and its plain bytes, so a host serves effects whose
/// kinds it was never built with, by their ids alone.
pub trait Effect {
    /// What the program asks.
    type Request: Kind + Encode<Bare> + Decode<Bare>;
    /// What it is answered.
    type Reply: Kind + Encode<Bare> + Decode<Bare>;
}

impl Env<Sampled> {
    /// Asks the host for the effect `E` with `request`, and answers with its reply.
    ///
    /// The ask holds the environment until it is answered, so a run has one round trip out at a time.
    pub fn effect<'env, E: Effect + 'env>(
        &'env mut self,
        request: &E::Request,
    ) -> impl Future<Output = Result<E::Reply, EffectError>> + use<'env, E> {
        let call = call::<E::Request>(request).map(|call| self.ask(Wants::Effect(call)));

        async move {
            let ResumeInput::EffectReply(result) = call.map_err(EffectError::Encode)?.await else {
                return Err(EffectError::Unanswered);
            };

            reply::<E::Reply>(&result)
        }
    }

    /// The host's wall time, in milliseconds since the Unix epoch: the driver's clock, as it reads it now.
    pub fn now(&mut self) -> impl Future<Output = Result<u64, EffectError>> + use<'_> {
        let time = self.effect::<ClockNow>(&ClockNow);

        async move { Ok(time.await?.millis) }
    }

    /// Waits until the host's wall time is at least `deadline_millis`, in milliseconds since the Unix epoch, and
    /// answers with it as it woke: at once when the deadline has passed. The driver holds the run, and no thread, while
    /// it waits.
    pub fn sleep_until(&mut self, deadline_millis: u64) -> impl Future<Output = Result<u64, EffectError>> + use<'_> {
        let time = self.effect::<ClockUntil>(&ClockUntil { deadline_millis });

        async move { Ok(time.await?.millis) }
    }
}

/// The call that asks for `request`: its kind, and its plain bytes.
fn call<R: Kind + Encode<Bare>>(request: &R) -> Result<EffectCall, EncodeError> {
    let mut out = Writer::<Bare>::new(());
    request.encode(&mut out)?;

    Ok(EffectCall { kind_key: R::KEY, kind_id: KindId::of::<R>(), payload: out.into_bytes() })
}

/// The `R` that `result` answers with, when it is of `R`'s kind, by its key and id, and its bytes read as one in full.
fn reply<R: Kind + Decode<Bare>>(result: &EffectResult) -> Result<R, EffectError> {
    let is_key = result.kind_key == R::KEY;
    let is_id = result.kind_id == KindId::of::<R>();
    if !(is_key && is_id) {
        return Err(EffectError::ReplyKind { kind_key: result.kind_key, kind_id: result.kind_id });
    }

    let mut budget = Budget::new(result.payload.len().saturating_mul(BYTES_PER_WRITTEN));
    let mut reader = Reader::<Bare>::new(&result.payload, &mut budget, ());
    let value = R::decode(&mut reader).map_err(EffectError::Decode)?;
    let trailing = reader.input().len();
    if trailing != 0 {
        return Err(EffectError::Decode(DecodeError::TrailingBytes { count: trailing }));
    }

    Ok(value)
}

/// Why an effect did not answer with its reply (ADR-0064).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EffectError {
    /// Its request does not encode.
    Encode(EncodeError),
    /// Its reply's bytes do not read as its kind.
    Decode(DecodeError),
    /// Its reply is of another kind than the effect's.
    ReplyKind {
        /// The key of the reply's kind.
        kind_key: KindKey,
        /// The id of the reply's kind.
        kind_id: KindId,
    },
    /// The run was resumed with something other than an effect's reply.
    Unanswered,
}

impl fmt::Display for EffectError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Encode(error) => write!(f, "the effect's request does not encode: {error}"),
            Self::Decode(error) => write!(f, "the effect's reply does not read: {error}"),
            Self::ReplyKind { kind_key, .. } => write!(f, "the effect was answered with a reply of kind {kind_key:?}"),
            Self::Unanswered => f.write_str("the run was not resumed with the effect's reply"),
        }
    }
}

impl Error for EffectError {}

impl From<EffectError> for FaultError {
    fn from(error: EffectError) -> Self {
        Self::new(error.to_string())
    }
}

/// Asks the driver's clock for the host's wall time: answered with a [`ClockTime`] at once (ADR-0064, §7).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.program.clock.now")]
pub struct ClockNow;

/// Asks the driver's clock to wake the run once the host's wall time is at least `deadline_millis`: answered with a
/// [`ClockTime`] as it wakes (ADR-0064, §7).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.program.clock.until")]
pub struct ClockUntil {
    /// The wall time to wake at, in milliseconds since the Unix epoch.
    pub deadline_millis: u64,
}

/// The host's wall time as the driver's clock read it, in milliseconds since the Unix epoch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.program.clock.time")]
pub struct ClockTime {
    /// Milliseconds since the Unix epoch.
    pub millis: u64,
}

impl Effect for ClockNow {
    type Request = Self;
    type Reply = ClockTime;
}

impl Effect for ClockUntil {
    type Request = Self;
    type Reply = ClockTime;
}
