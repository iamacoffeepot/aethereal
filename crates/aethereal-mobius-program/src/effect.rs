//! Effects: what a sampled program asks its host for, typed as a request and its reply, and the driver's own clock
//! among them (ADR-0064, §7).
//!
//! An effect crosses the module's boundary as an [`EffectCall`], its request's kind and plain bytes, and is answered
//! with an [`EffectResult`], its reply's. Its host mediates it: a driver answers the [`Clock`](ClockNow)'s itself, and
//! relays any other to the actor that registered for its kind.

use crate::run::Wants;
use crate::{EffectCall, EffectResult, EffectSet, Env, FaultError, ListsEffect, ResumeInput, Sampled, unpack};
use aethereal_data::{
    Bare, Budget, Decode, DecodeError, Encode, EncodeError, Kind, KindId, KindKey, Plain, Reader, Writer, to_bytes,
};
use aethereal_mobius_journal::framing::BYTES_PER_WRITTEN;
use alloc::string::ToString;
use alloc::vec::Vec;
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

impl<Effects: EffectSet> Env<Sampled<Effects>> {
    /// Asks the host for the effect `E` with `request`, and answers with its reply.
    ///
    /// `E` must be listed in this program's `Sampled<Effects>` tuple; calling an undeclared effect fails to build.
    /// The ask holds the environment until it is answered, so a run has one round trip out at a time.
    pub fn effect<'env, E: Effect + 'env, I>(
        &'env mut self,
        request: &E::Request,
    ) -> impl Future<Output = Result<E::Reply, EffectError>> + use<'env, E, Effects, I>
    where
        Effects: ListsEffect<E, I>,
    {
        let call = call::<E::Request>(request).map(|call| self.ask(Wants::Effect(call)));

        async move {
            let ResumeInput::EffectReply(result) = call.map_err(EffectError::Encode)?.await else {
                return Err(EffectError::Unanswered);
            };

            reply::<E::Reply>(&result)
        }
    }

    /// The host's wall time, in milliseconds since the Unix epoch: the driver's clock, as it reads it now.
    pub fn now<I>(&mut self) -> impl Future<Output = Result<u64, EffectError>> + use<'_, Effects, I>
    where
        Effects: ListsEffect<ClockNow, I>,
    {
        let time = self.effect::<ClockNow, I>(&ClockNow);

        async move { Ok(time.await?.millis) }
    }

    /// Waits until the host's wall time is at least `deadline_millis`, in milliseconds since the Unix epoch, and
    /// answers with it as it woke: at once when the deadline has passed. The driver holds the run, and no thread, while
    /// it waits.
    pub fn sleep_until<I>(
        &mut self,
        deadline_millis: u64,
    ) -> impl Future<Output = Result<u64, EffectError>> + use<'_, Effects, I>
    where
        Effects: ListsEffect<ClockUntil, I>,
    {
        let time = self.effect::<ClockUntil, I>(&ClockUntil { deadline_millis });

        async move { Ok(time.await?.millis) }
    }
}

/// The request of the effect `E` that the plain bytes of an [`EffectCall`], `bytes`, ask for: what the handler of a
/// capability reads a [`HandleEffect`](crate::HandleEffect)'s call with (ADR-0064, §7).
///
/// # Errors
///
/// [`EffectDecodeError::WrongKind`] when the call asks for a request of another kind than `E`'s, by its key and id,
/// which its handler refuses; [`EffectDecodeError::Unreadable`] when the bytes do not read as a call, or its request's
/// as one of `E`'s in full.
pub fn decode_effect_request<E: Effect>(bytes: &[u8]) -> Result<E::Request, EffectDecodeError> {
    let call = unpack::<EffectCall>(bytes).map_err(EffectDecodeError::Unreadable)?;
    let is_key = call.kind_key == E::Request::KEY;
    let is_id = call.kind_id == KindId::of::<E::Request>();
    if !(is_key && is_id) {
        return Err(EffectDecodeError::WrongKind { kind_key: call.kind_key, kind_id: call.kind_id });
    }

    read::<E::Request>(&call.payload).map_err(EffectDecodeError::Unreadable)
}

/// The plain bytes of the [`EffectResult`] that answers the effect `E` with `reply`: what the handler of a capability
/// puts for [`EffectHandled::Replied`](crate::EffectHandled::Replied) (ADR-0064, §7).
///
/// # Errors
///
/// Why `reply` does not encode.
pub fn encode_effect_reply<E: Effect>(reply: &E::Reply) -> Result<Vec<u8>, EncodeError> {
    let result = EffectResult { kind_key: E::Reply::KEY, kind_id: KindId::of::<E::Reply>(), payload: write(reply)? };

    to_bytes(&result)
}

/// The call that asks for `request`: its kind, and its plain bytes.
fn call<R: Kind + Encode<Bare>>(request: &R) -> Result<EffectCall, EncodeError> {
    Ok(EffectCall { kind_key: R::KEY, kind_id: KindId::of::<R>(), payload: write(request)? })
}

/// The `R` that `result` answers with, when it is of `R`'s kind, by its key and id, and its bytes read as one in full.
fn reply<R: Kind + Decode<Bare>>(result: &EffectResult) -> Result<R, EffectError> {
    let is_key = result.kind_key == R::KEY;
    let is_id = result.kind_id == KindId::of::<R>();
    if !(is_key && is_id) {
        return Err(EffectError::ReplyKind { kind_key: result.kind_key, kind_id: result.kind_id });
    }

    read::<R>(&result.payload).map_err(EffectError::Decode)
}

/// The plain bytes of `value`, as an effect's request or reply crosses the module's boundary.
fn write<T: Encode<Bare>>(value: &T) -> Result<Vec<u8>, EncodeError> {
    let mut out = Writer::<Bare>::new(());
    value.encode(&mut out)?;

    Ok(out.into_bytes())
}

/// The `T` that the plain bytes `payload` hold in full, within the budget a value read back from its bytes is allowed.
fn read<T: Decode<Bare>>(payload: &[u8]) -> Result<T, DecodeError> {
    let mut budget = Budget::new(payload.len().saturating_mul(BYTES_PER_WRITTEN));
    let mut reader = Reader::<Bare>::new(payload, &mut budget, ());
    let value = T::decode(&mut reader)?;
    let trailing = reader.input().len();
    if trailing != 0 {
        return Err(DecodeError::TrailingBytes { count: trailing });
    }

    Ok(value)
}

/// Why the plain bytes of an [`EffectCall`] do not hold a request of an effect (ADR-0064, §7).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EffectDecodeError {
    /// The bytes do not read as a call, or its request's as one of the effect's.
    Unreadable(DecodeError),
    /// The call asks for a request of another kind than the effect's.
    WrongKind {
        /// The key of the request's kind.
        kind_key: KindKey,
        /// The id of the request's kind.
        kind_id: KindId,
    },
}

impl fmt::Display for EffectDecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unreadable(error) => write!(f, "the effect's call does not read: {error}"),
            Self::WrongKind { kind_key, .. } => write!(f, "the effect asks for a request of kind {kind_key:?}"),
        }
    }
}

impl Error for EffectDecodeError {}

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
#[kind(name = "mobius.program.clock.now")]
pub struct ClockNow;

/// Asks the driver's clock to wake the run once the host's wall time is at least `deadline_millis`: answered with a
/// [`ClockTime`] as it wakes (ADR-0064, §7).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "mobius.program.clock.until")]
pub struct ClockUntil {
    /// The wall time to wake at, in milliseconds since the Unix epoch.
    pub deadline_millis: u64,
}

/// The host's wall time as the driver's clock read it, in milliseconds since the Unix epoch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "mobius.program.clock.time")]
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

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    #[test]
    fn a_handler_reads_the_request_a_run_asks_and_the_run_reads_the_reply_it_puts() {
        // Catches a handler's side that reads or writes the effect otherwise than a run's: a reply stamped with the
        // request's kind, or a request read from the call whole rather than from its payload.
        let Ok(asked) = call(&ClockUntil { deadline_millis: 42 }).and_then(|call| to_bytes(&call)) else {
            panic!("a call encodes");
        };
        let Ok(replied) = encode_effect_reply::<ClockUntil>(&ClockTime { millis: 43 }) else {
            panic!("a reply encodes");
        };
        let Ok(result) = unpack::<EffectResult>(&replied) else {
            panic!("a reply's result reads");
        };

        assert_eq!(decode_effect_request::<ClockUntil>(&asked), Ok(ClockUntil { deadline_millis: 42 }));
        assert_eq!(reply::<ClockTime>(&result), Ok(ClockTime { millis: 43 }));
    }

    #[test]
    fn a_call_of_another_kind_is_the_wrong_kind_and_bytes_that_do_not_read_are_unreadable() {
        // Catches a call of another kind read as the effect's when its payload happens to read as one, a key or an id
        // alone compared, and a call or payload that does not read, or reads with bytes over, taken as the wrong kind
        // or read short.
        let of = |kind_key, kind_id, payload: Vec<u8>| {
            let Ok(bytes) = to_bytes(&EffectCall { kind_key, kind_id, payload }) else {
                panic!("a call encodes");
            };
            decode_effect_request::<ClockNow>(&bytes)
        };
        let now = ClockNow::KEY;
        let now_id = KindId::of::<ClockNow>();
        let until = ClockUntil::KEY;
        let until_id = KindId::of::<ClockUntil>();

        assert_eq!(of(now, now_id, Vec::new()), Ok(ClockNow));
        assert_eq!(
            of(until, until_id, Vec::new()),
            Err(EffectDecodeError::WrongKind { kind_key: until, kind_id: until_id })
        );
        assert!(matches!(of(now, until_id, Vec::new()), Err(EffectDecodeError::WrongKind { .. })));
        assert!(matches!(of(until, now_id, Vec::new()), Err(EffectDecodeError::WrongKind { .. })));
        assert!(matches!(of(now, now_id, vec![0]), Err(EffectDecodeError::Unreadable(_))));
        assert!(matches!(decode_effect_request::<ClockNow>(&[0xff]), Err(EffectDecodeError::Unreadable(_))));
    }
}
