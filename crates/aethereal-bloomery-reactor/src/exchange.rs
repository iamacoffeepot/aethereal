//! What a view's fold or a reaction shares with its poll runner: the one round trip it has out at a time, asked from
//! inside its future and answered from outside it (ADR-0065, §5).
//!
//! A round trip posts what it asks to the exchange and waits there; nothing wakes the future but its runner polling it
//! again once it has written the answer in, so its waker does nothing.

use aethereal_bloomery_journal::framing::BYTES_PER_WRITTEN;
use aethereal_bloomery_journal::{ErasedRef, Journaled, Ref};
use aethereal_bloomery_program::{FetchedBatch, ReadBatch, ReadError, decode};
use aethereal_data::{Bare, Budget, Decode, DecodeError, Encode, EncodeError, Kind, Reader, Writer};
use alloc::rc::Rc;
use alloc::vec::Vec;
use core::cell::RefCell;
use core::future::Future;
use core::mem;
use core::pin::Pin;
use core::task::{Context, Poll};

/// The round trip a future and its runner share: what it asks, `A`, and what it is answered, `R`.
pub enum Exchange<A, R> {
    /// Nothing asked or answered.
    Quiet,
    /// A round trip asked for this, and the runner has yet to take it out.
    Asking(A),
    /// The runner took the ask out, and the future waits to be resumed.
    Awaiting,
    /// The future was resumed with this, for the round trip to take.
    Answered(R),
}

/// The plain bytes of each artifact a read asked for, in its order: none for one the journal lacks.
pub type Artifacts = Vec<Option<Vec<u8>>>;

/// An exchange shared between a future and its runner.
pub type Shared<A, R> = Rc<RefCell<Exchange<A, R>>>;

/// A fresh exchange, nothing asked.
pub fn shared<A, R>() -> Shared<A, R> {
    Rc::new(RefCell::new(Exchange::Quiet))
}

/// What the future posted since the runner last looked, leaving the exchange awaiting its answer.
pub fn take<A, R>(exchange: &Shared<A, R>) -> Exchange<A, R> {
    mem::replace(&mut *exchange.borrow_mut(), Exchange::Awaiting)
}

/// One round trip through an exchange: it asks, once, then waits until it is answered.
pub struct Ask<A, R> {
    exchange: Shared<A, R>,
    state: Asking<A>,
}

/// Where a round trip stands.
enum Asking<A> {
    /// It has yet to ask for this.
    Unasked(A),
    /// It asked, and waits for the answer.
    Asked,
}

impl<A, R> Ask<A, R> {
    /// A round trip through `exchange` for `asks`.
    pub fn new(exchange: &Shared<A, R>, asks: A) -> Self {
        Self { exchange: Rc::clone(exchange), state: Asking::Unasked(asks) }
    }
}

impl<A: Unpin, R> Future for Ask<A, R> {
    type Output = R;

    fn poll(mut self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<R> {
        let this = &mut *self;
        match mem::replace(&mut this.state, Asking::Asked) {
            Asking::Unasked(asks) => {
                *this.exchange.borrow_mut() = Exchange::Asking(asks);
                Poll::Pending
            }
            Asking::Asked => {
                let mut exchange = this.exchange.borrow_mut();
                match mem::replace(&mut *exchange, Exchange::Awaiting) {
                    Exchange::Answered(answer) => Poll::Ready(answer),
                    other => {
                        *exchange = other;
                        Poll::Pending
                    }
                }
            }
        }
    }
}

/// A read of the artifacts `refs` name, in one round trip through `exchange`: `asks` makes what the round trip posts of
/// their references, and `artifacts` takes the plain bytes handed in out of its answer, none when it is answered with
/// something else. Nothing to read is answered at once, without a round trip.
pub fn read_through<K: Kind + Decode<Journaled>, A: Unpin, R>(
    exchange: &Shared<A, R>,
    refs: &[Ref<K>],
    asks: fn(Vec<ErasedRef>) -> A,
    artifacts: fn(R) -> Option<Artifacts>,
) -> impl Future<Output = Vec<Result<K, ReadError>>> + use<K, A, R> {
    let refs = refs.to_vec();
    let ask =
        (!refs.is_empty()).then(|| Ask::new(exchange, asks(refs.iter().map(|reference| reference.erase()).collect())));

    async move {
        let answered = match ask {
            Some(ask) => artifacts(ask.await),
            None => Some(Vec::new()),
        };

        read_answered(refs, answered)
    }
}

/// Reads every artifact in `batch` (possibly of different kinds) in one round trip through `exchange`: `asks` makes
/// what the round trip posts of their references, and `artifacts` takes the plain bytes handed in out of its answer,
/// none when it is answered with something else. An empty batch answers at once without a round trip.
pub fn read_batch_through<A: Unpin, R>(
    exchange: &Shared<A, R>,
    batch: ReadBatch,
    asks: fn(Vec<ErasedRef>) -> A,
    artifacts: fn(R) -> Option<Artifacts>,
) -> impl Future<Output = FetchedBatch> + use<A, R> {
    let refs = batch.into_refs();
    let expected = refs.len();
    let ask = (!refs.is_empty()).then(|| Ask::new(exchange, asks(refs)));

    async move {
        let answered = match ask {
            Some(ask) => artifacts(ask.await),
            None => Some(Vec::new()),
        };

        FetchedBatch::from_answered(expected, answered)
    }
}

/// Each artifact `refs` named, read from `artifacts`, the plain bytes its runner handed in for them in their order:
/// none when it was resumed with something other than artifacts, or with another count of them. The journal checked
/// the bytes against each reference as it fetched them, so only their kind's layout is read here.
fn read_answered<K: Kind + Decode<Journaled>>(
    refs: Vec<Ref<K>>,
    artifacts: Option<Artifacts>,
) -> Vec<Result<K, ReadError>> {
    let Some(artifacts) = artifacts.filter(|artifacts| artifacts.len() == refs.len()) else {
        return refs.iter().map(|_| Err(ReadError::Unanswered)).collect();
    };

    refs.into_iter().zip(artifacts).map(|(reference, payload)| read_one(reference.erase(), payload)).collect()
}

/// The `K` that `payload`, the plain bytes handed in for `reference`, holds.
fn read_one<K: Kind + Decode<Journaled>>(reference: ErasedRef, payload: Option<Vec<u8>>) -> Result<K, ReadError> {
    let payload = payload.ok_or(ReadError::Missing(reference))?;

    decode(&payload).map_err(|error| ReadError::Decode { reference, error })
}

/// The `T` that `payload`, written at [`Bare`] as a view's queries and answers are, holds in
/// full, within the budget a value read back from its bytes is allowed.
///
/// # Errors
///
/// Why the bytes are not a `T`: they do not decode as one within the budget, or bytes are left past it.
pub fn from_bare<T: Decode<Bare>>(payload: &[u8]) -> Result<T, DecodeError> {
    let mut budget = Budget::new(payload.len().saturating_mul(BYTES_PER_WRITTEN));
    let mut reader = Reader::<Bare>::new(payload, &mut budget, ());
    let value = T::decode(&mut reader)?;
    let trailing = reader.input().len();
    if trailing != 0 {
        return Err(DecodeError::TrailingBytes { count: trailing });
    }

    Ok(value)
}

/// The plain bytes of `value`, written at [`Bare`] as a view's queries and answers are.
///
/// # Errors
///
/// Why `value` does not encode.
pub fn to_bare<T: Encode<Bare>>(value: &T) -> Result<Vec<u8>, EncodeError> {
    let mut out = Writer::<Bare>::new(());
    value.encode(&mut out)?;

    Ok(out.into_bytes())
}
