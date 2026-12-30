//! Replaying a guest turn's outbox records into host effects (ADR-0015).

mod claims;
mod jobs;
mod sends;
mod spawns;

use super::Running;
use super::answering::Given;
use super::instance::Holdings;
use claims::{hand_reliances, hold_to_claims, hold_to_stages};
use jobs::{Unfiled, cancels};
pub(super) use sends::carried_pins;
use sends::send_pins;
use spawns::{hand_births, spawn, stand};

use aethereal_actor::records::{
    self, Handed, HoldRecord, LineRecord, OutHead, Requesting, SendRecord, Span, Stopped, TurnEnds, UnreadRecord,
    WatchRecord,
};
use aethereal_actor::{
    Broke, Due, FalseRely, FalseSend, FalseWatch, Fault, Hosted, Level, NotOwed, Request, Seated, Tie, Tied, Written,
};
use aethereal_data::{KindId, Str, text};

/// Hands the `next` turn of those `head` says the guest ran into `hosted`, read from the guest's memory `data` where
/// it wrote them, the turns before it ending where `before` says: the children it spawned, their seats taken from
/// those `given` holds, which the host gave the call; the children of other code the host began for it, from
/// `given`; its sends, each checked as a native send is at its call; its lines; the children that began, each kept
/// in the instance, the one `living` numbers, added to the actors `living` holds unless the turn failed; and how it
/// ended. Answers with that, and where it ends.
///
/// # Errors
///
/// Why the call broke, as the guest ran no such turn, or its records do not read back or name what it was not
/// given.
#[allow(clippy::too_many_arguments, reason = "what a replay reads and what it hands back to, each its own")]
pub(super) fn replay(
    data: &[u8],
    running: &Running,
    head: &OutHead,
    next: u32,
    before: TurnEnds,
    given: &mut Given,
    holdings: &Holdings,
    (instance, actors): (u64, &mut Vec<Seated>),
    hosted: &mut Hosted<'_>,
) -> Result<(Result<(), Fault>, TurnEnds), Broke> {
    let actors_before = actors.len();
    let replayed = replay_records(data, running, head, next, before, given, holdings, (instance, actors), hosted);
    // A failed turn's children are dropped by the engine, and never live in the instance; nor do those of a turn whose
    // records do not read back.
    let has_more = actors.len() > actors_before;
    let is_kept = matches!(replayed, Ok((Ok(()), _)));
    if has_more && !is_kept {
        actors.truncate(actors_before);
    }

    replayed
}

/// What [`replay`] hands back, the children kept in the instance added to the actors `living` holds whatever the turn's
/// end.
#[allow(clippy::too_many_arguments, reason = "what a replay reads and what it hands back to, each its own")]
pub(super) fn replay_records(
    data: &[u8],
    running: &Running,
    head: &OutHead,
    next: u32,
    before: TurnEnds,
    given: &mut Given,
    holdings: &Holdings,
    living: (u64, &mut Vec<Seated>),
    hosted: &mut Hosted<'_>,
) -> Result<(Result<(), Fault>, TurnEnds), Broke> {
    let was_run = next < head.ran;
    if !was_run {
        return Err(Broke::Garbled);
    }
    let ends = record(data, head.turns_at, next, TurnEnds::BYTES).and_then(TurnEnds::read).ok_or(Broke::Garbled)?;
    // Most calls read all the mail they are handed.
    let unread = head.unread > 0;
    if unread {
        unread_in(data, head, next, hosted)?;
    }
    let spawns = ends.spawns > before.spawns;
    if spawns && !spawn(data, &running.code, head, before, ends, given, hosted)? {
        return Ok((Err(Fault::new(&FalseSend).unwrap_or_else(|_| Broke::Garbled.fault())), ends));
    }
    // Each child of other code is handed over before the turn's sends are checked, which may be to it.
    let has_births = !given.births.is_empty();
    if has_births {
        hand_births(given, next, hosted)?;
    }
    // A request held is held before the turn's sends are checked, so an answer to it among them is refused (ADR-0017).
    let holds = ends.holds > before.holds;
    if holds && !held(data, head, before, hosted)? {
        return Ok((Err(NotOwed.into()), ends));
    }
    // A job takes a count among what its runner sends, so each is filed between the sends it ran between (ADR-0018).
    let mut jobs = Unfiled::of(data, head, before, ends)?;
    for index in before.sends..ends.sends {
        let honest = jobs.file_due(data, holdings, given, hosted)?;
        if let Err(fault) = honest {
            return Ok((Err(fault), ends));
        }
        let send =
            record(data, head.sends_at, index, SendRecord::BYTES).and_then(SendRecord::read).ok_or(Broke::Garbled)?;
        let bytes = lying(data, send.bytes).ok_or(Broke::Garbled)?;
        let request = match send.request {
            Requesting::Not => Request::Not,
            Requesting::Replies => Request::Replies,
            Requesting::Asks { answer, context, due } => asks(data, (answer, due), context, holdings, given)?,
            Requesting::Answers { request } => Request::Answers { request },
        }; // Most mail refers to no blob, and a call whose mail refers to none wrote no reference.
        let pins = if head.refs == 0 {
            Some(Vec::new())
        } else {
            send_pins(data, head, index, bytes, holdings, given)
        };
        let Some(pins) = pins else {
            return Ok((Err(false_send(&send, "it refers to a blob its sender does not hold", hosted)), ends));
        };
        let is_refused = hosted.send(send.by, send.to, send.kind, bytes, request, &pins).is_err();
        if is_refused {
            return Ok((Err(false_send(&send, "its sender or its receiver does not declare it", hosted)), ends));
        }
    }
    let honest = jobs.file_rest(data, holdings, given, hosted)?;
    if let Err(fault) = honest {
        return Ok((Err(fault), ends));
    }
    cancels(data, head, before, ends, hosted)?;
    log_lines(data, head, before, ends, hosted)?;
    let stands = ends.stood > before.stood;
    if stands {
        stand(data, running, head, before, ends, given, holdings, living, hosted)?;
    }
    // A proof the guest vouched for is checked once the turn's children are known, which it may be of.
    if hand_reliances(given, next, hosted).is_err() {
        return Ok((Err(Fault::new(&FalseRely).unwrap_or_else(|_| Broke::Garbled.fault())), ends));
    }
    for index in before.watches..ends.watches {
        let watch = record(data, head.watches_at, index, WatchRecord::BYTES)
            .and_then(WatchRecord::read)
            .ok_or(Broke::Garbled)?;
        let is_false = hosted.watch(watch.by, watch.of).is_err();
        if is_false {
            return Ok((Err(Fault::new(&FalseWatch).unwrap_or_else(|_| Broke::Garbled.fault())), ends));
        }
    }
    // Most turns claim nothing of a resource.
    let claims = ends.claims > before.claims;
    if claims {
        let honest = hold_to_claims(data, head, before, ends, given, hosted)?;
        if let Err(fault) = honest {
            return Ok((Err(fault), ends));
        }
    }
    // Most turns ask nothing of the lifecycle.
    let stages = ends.stages > before.stages;
    if stages {
        let honest = hold_to_stages(data, head, before, ends, hosted)?;
        if let Err(fault) = honest {
            return Ok((Err(fault), ends));
        }
    }
    let is_last = next + 1 == head.ran;
    let ended = match head.stopped {
        _ if !is_last => Ok(()),
        Stopped::No => Ok(()),
        // A `begin` cannot close its actor, so a record that says one did does not read back.
        Stopped::Closed if !hosted.may_close() => return Err(Broke::Garbled),
        Stopped::Closed => {
            hosted.close();
            Ok(())
        }
        Stopped::Failed { fault } => Err(lying(data, fault).and_then(records::fault_at).ok_or(Broke::Garbled)?),
    };
    Ok((ended, ends))
}

/// The fault of a turn whose `send` its host refused for `why`, which it logs first as the turn's actor, naming the
/// mail's kind and its receiver: the fault says only that a send was false (ADR-0015). The kind is named as its
/// receiver or its sender declares it, and by its id when neither does. Kept out of line, as an honest guest's mail is
/// never refused.
#[cold]
#[inline(never)]
fn false_send(send: &SendRecord, why: &str, hosted: &mut Hosted<'_>) -> Fault {
    let (table, _, _) = hosted.lent();
    let named = |actor: Seated| table.declared(actor.id)?.kind_name(send.kind).map(Str::copy_str);
    let kind = named(send.to).or_else(|| named(send.by)).unwrap_or_else(|| text!("{:?}", send.kind));
    let to = table.path_of(send.to.id).map_or_else(|| text!("{:#018x}", send.to.id.bits()), |path| text!("{path}"));

    let _ = hosted.log(hosted.me(), Level::Error, &text!("refused its send of {kind} to {to}: {why}"));

    Fault::bare::<FalseSend>()
}

/// Asks `hosted`'s engine to answer or drop the mail of the call's `turn`th turn, when the guest's library found it did
/// not read and ran no handler for it: the engine answers a request `Unreadable`, and drops other mail, as the actor's
/// log records (ADR-0017). Kept out of line, as most mail reads.
///
/// # Errors
///
/// [`Broke::Garbled`] when a record does not read back, or names a turn that handled no item.
#[cold]
#[inline(never)]
pub(super) fn unread_in(data: &[u8], head: &OutHead, turn: u32, hosted: &mut Hosted<'_>) -> Result<(), Broke> {
    for index in 0..head.unread {
        let record = record(data, head.unread_at, index, UnreadRecord::BYTES)
            .and_then(UnreadRecord::read)
            .ok_or(Broke::Garbled)?;
        let is_turn = record.turn == turn;
        if is_turn {
            hosted.unread(record.reason).ok_or(Broke::Garbled)?;
        }
    }

    Ok(())
}

/// `wrote`, the head of what a call that runs one turn asked for.
///
/// # Errors
///
/// [`Broke::Garbled`] when it says the call ran another number of turns.
pub(super) fn one_turn(wrote: OutHead) -> Result<OutHead, Broke> {
    let is_one = wrote.ran == 1;
    if !is_one {
        return Err(Broke::Garbled);
    }

    Ok(wrote)
}

/// The `index`th record of `len` bytes of those that begin at `at` in the guest's memory `data`.
pub(super) fn record(data: &[u8], at: u32, index: u32, len: usize) -> Option<&[u8]> {
    let start = usize::try_from(at).ok()? + usize::try_from(index).ok()? * len;

    data.get(start..start + len)
}

/// The bytes `span` says lie in the guest's memory `data`.
pub(super) fn lying(data: &[u8], span: Span) -> Option<&[u8]> {
    let start = usize::try_from(span.at).ok()?;

    data.get(start..start + usize::try_from(span.len).ok()?)
}

/// Whether `hosted` holds the request its turn handles, as its guest's code held it, the turn's after `before` among
/// the call's that `head` heads in `data` (ADR-0017). Kept out of line, as most turns hold nothing.
///
/// # Errors
///
/// [`Broke::Garbled`] when the record does not read back.
#[cold]
#[inline(never)]
pub(super) fn held(data: &[u8], head: &OutHead, before: TurnEnds, hosted: &mut Hosted<'_>) -> Result<bool, Broke> {
    let last = head.ran.checked_sub(1).ok_or(Broke::Garbled)?;
    let all = record(data, head.turns_at, last, TurnEnds::BYTES).and_then(TurnEnds::read).ok_or(Broke::Garbled)?;
    let holds_at = head.holds_at(all.watches, all.claims).ok_or(Broke::Garbled)?;
    let hold = record(data, holds_at, before.holds, HoldRecord::BYTES).and_then(HoldRecord::read);
    let HoldRecord { answer } = hold.ok_or(Broke::Garbled)?;

    Ok(hosted.hold(answer).is_ok())
}

/// Logs in `hosted` each line the turn after `before` among the call's that `head` heads in `data` logged, up to `ends`,
/// as its guest's code logged it.
///
/// # Errors
///
/// [`Broke::Garbled`] when a record or its text does not read back, or names an actor that may not log in the turn.
pub(super) fn log_lines(
    data: &[u8],
    head: &OutHead,
    before: TurnEnds,
    ends: TurnEnds,
    hosted: &mut Hosted<'_>,
) -> Result<(), Broke> {
    for index in before.lines..ends.lines {
        let line =
            record(data, head.lines_at, index, LineRecord::BYTES).and_then(LineRecord::read).ok_or(Broke::Garbled)?;
        let text = lying(data, line.text).and_then(|text| str::from_utf8(text).ok()).ok_or(Broke::Garbled)?;
        hosted.log(line.by, line.level, text).ok_or(Broke::Garbled)?;
    }

    Ok(())
}

/// What mail of `kind` tied as `tie` is handed into a guest as: mail that asks a request, due as `due` says, which its
/// turn answers now or holds, and whose deadline what it asks inherits; or mail as it came (ADR-0017, ADR-0041).
pub(super) fn handed_mail(kind: KindId, tie: Tie, due: Due) -> Handed {
    match tie.read() {
        Tied::Asks(request) => Handed::Asks { kind, request, due },
        Tied::Tell | Tied::Answers(_) | Tied::Unanswered(_) => Handed::Mail { kind },
    }
}

/// What a guest's send that asks a request, answered with a kind `answer` names by `due`, is to it, the context it
/// keeps for the request where `context` says in `data`, as [`records::carried`] reads it, with a pin on each blob it
/// refers to: each a blob `holdings` hold a reference to, or `given` offered. Kept out of line, as most mail asks
/// nothing.
///
/// # Errors
///
/// [`Broke::Forged`] when it refers to a blob that is neither, and [`Broke::Garbled`] when it does not read back.
#[cold]
#[inline(never)]
pub(super) fn asks(
    data: &[u8],
    (answer, due): (KindId, Due),
    context: Span,
    holdings: &Holdings,
    given: &Given,
) -> Result<Request, Broke> {
    let carried = lying(data, context).ok_or(Broke::Garbled)?;
    let pins = carried_pins(carried, holdings, &given.offered)?;
    let (context, _) = records::carried(carried).ok_or(Broke::Garbled)?;

    Ok(Request::Asks { answer, context: Written::new(context.to_vec(), pins), due })
}

/// A count the guest's 32-bit memory holds.
pub(super) fn count(count: usize) -> u32 {
    u32::try_from(count).unwrap_or(u32::MAX)
}
