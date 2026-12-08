//! How every handler answers the driver for an effect (ADR-0064, §7): a reply of the effect's kind, a refusal, or a
//! failure, each put as a blob; and, when the engine has no room for it, the effect let go unanswered, which the driver
//! reads as a handler that did not answer, and fails its run.

use aethereal_actor::{Fault, Guard, Held, Refused, Reply, Turn, Utf8};
use aethereal_bloomery_program::{Effect, EffectHandled, encode_effect_reply};

/// Answers the effect `held`, of `E`, with `reply`.
///
/// # Errors
///
/// Why `reply` does not encode, or the answer could not be sent.
pub fn answer<E: Effect, A>(held: Held<EffectHandled>, reply: &E::Reply, turn: &mut Turn<'_, A>) -> Result<(), Fault> {
    let Some(handled) = replied_with::<E, _, _>(reply, turn)? else {
        // The engine had no room for the reply: the effect is let go, which the driver reads as unanswered.
        drop(held);
        return Ok(());
    };
    turn.answer(held, &handled)?;

    Ok(())
}

/// Answers the effect asked in this turn, of `E`, with `reply`.
///
/// # Errors
///
/// Why `reply` does not encode.
#[cfg(any(feature = "https", feature = "library"))]
pub fn replied<E: Effect, A, G: Guard<A>>(
    reply: &E::Reply,
    turn: &mut Turn<'_, A, G>,
) -> Result<Reply<EffectHandled>, Fault> {
    let Some(handled) = replied_with::<E, _, _>(reply, turn)? else {
        return Ok(let_go(turn));
    };

    Ok(Reply::Now(handled))
}

/// Fails the effect `held`, as `detail` says: the run fails.
///
/// # Errors
///
/// Why the answer could not be sent.
#[cfg(any(feature = "tools", feature = "library"))]
pub fn fail<A>(held: Held<EffectHandled>, detail: &str, turn: &mut Turn<'_, A>) -> Result<(), Fault> {
    let Ok(detail) = put_detail(detail, turn) else {
        // The engine had no room for the detail: the effect is let go, which the driver reads as unanswered.
        drop(held);
        return Ok(());
    };
    turn.answer(held, &EffectHandled::Failed { detail })?;

    Ok(())
}

/// Refuses the effect asked in this turn, as `detail` says: the run fails as a disallowed effect.
pub fn denied<A, G: Guard<A>>(detail: &str, turn: &mut Turn<'_, A, G>) -> Reply<EffectHandled> {
    let Ok(detail) = put_detail(detail, turn) else {
        return let_go(turn);
    };

    Reply::Now(EffectHandled::Denied { detail })
}

/// Fails the effect asked in this turn, as `detail` says: the run fails.
pub fn failed<A, G: Guard<A>>(detail: &str, turn: &mut Turn<'_, A, G>) -> Reply<EffectHandled> {
    let Ok(detail) = put_detail(detail, turn) else {
        return let_go(turn);
    };

    Reply::Now(EffectHandled::Failed { detail })
}

/// The driver's answer that hands the run `reply`, of `E`: none when the engine has no room for it.
fn replied_with<E: Effect, A, G: Guard<A>>(
    reply: &E::Reply,
    turn: &mut Turn<'_, A, G>,
) -> Result<Option<EffectHandled>, Fault> {
    let Ok(reply) = turn.put(encode_effect_reply::<E>(reply)?) else {
        return Ok(None);
    };

    Ok(Some(EffectHandled::Replied { reply }))
}

/// `detail` put as a [`Utf8`] blob, written once into a buffer of the actor's pool.
fn put_detail<A, G: Guard<A>>(detail: &str, turn: &mut Turn<'_, A, G>) -> Result<Utf8, Refused> {
    let (doing, pool) = turn.split();
    let mut buffer = pool.utf8(detail.len());
    buffer.push_str(detail);

    doing.put_utf8(buffer)
}

/// Lets the effect asked in this turn go unanswered, as the engine has no room for what would answer it: the driver
/// fails its run, as it does a run whose handler did not answer.
pub fn let_go<A, G: Guard<A>>(turn: &mut Turn<'_, A, G>) -> Reply<EffectHandled> {
    let (held, later) = turn.hold();
    drop(held);

    Reply::Later(later)
}
