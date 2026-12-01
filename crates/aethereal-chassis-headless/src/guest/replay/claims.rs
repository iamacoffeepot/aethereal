//! Replaying guest resource claims, reliances, vouches, and stage subscriptions.

use super::super::answering::{Checked, Given, ReliedIn, Vouched, Wrote};
use super::record;

use aethereal_actor::records::{ClaimRecord, OutHead, StageRecord, TurnEnds};
use aethereal_actor::{Broke, Claimed, FalseRely, FalseStage, Fault, Hosted, NotHeld, ProtocolId, Relying};

/// Holds the guest to what a turn claimed of its resources, from the first claim after those `before` ends at to the
/// last `ends` does, in the order claimed, each sent piece of mail it names counted from the turn's first (ADR-0010).
/// What the host handed a child of other code as it began it, which `given` notes, was done already: the claims of it
/// are passed over, and the claim that it went in the config must be of one handed so. Answers with the fault the turn
/// fails with when a claim is false.
///
/// # Errors
///
/// [`Broke::Garbled`] when a record does not read back.
#[cold]
#[inline(never)]
pub(super) fn hold_to_claims(
    data: &[u8],
    head: &OutHead,
    before: TurnEnds,
    ends: TurnEnds,
    given: &Given,
    hosted: &mut Hosted<'_>,
) -> Result<Result<(), Fault>, Broke> {
    let false_claim = || Err(Fault::new(&NotHeld).unwrap_or_else(|_| Broke::Garbled.fault()));
    let last = head.ran.checked_sub(1).ok_or(Broke::Garbled)?;
    let all = record(data, head.turns_at, last, TurnEnds::BYTES).and_then(TurnEnds::read).ok_or(Broke::Garbled)?;
    let claims_at = head.claims_at(all.watches).ok_or(Broke::Garbled)?;
    for index in before.claims..ends.claims {
        let ClaimRecord(mut claim) =
            record(data, claims_at, index, ClaimRecord::BYTES).and_then(ClaimRecord::read).ok_or(Broke::Garbled)?;
        let was_handed = given.handed.contains(&claim.ticket);
        if was_handed {
            continue;
        }
        if let Claimed::Carried { send } = claim.what {
            let Some(send) = send.checked_sub(before.sends) else {
                return Ok(false_claim());
            };
            claim.what = Claimed::Carried { send };
        }
        let is_false = hosted.claim(claim).is_err();
        if is_false {
            return Ok(false_claim());
        }
    }

    Ok(Ok(()))
}

/// Holds the guest to each proof the call's `turn`th turn vouched it checked itself, as [`hold_to_vouches`] does, then
/// hands `hosted` what the proofs its host checked for the turn rely on, as [`hand_relied`] does (ADR-0054).
///
/// # Errors
///
/// [`FalseRely`] when a vouched proof does not hold, or a proof names a holder the turn does not speak for.
#[inline]
pub(super) fn hand_reliances(given: &mut Given, turn: u32, hosted: &mut Hosted<'_>) -> Result<(), FalseRely> {
    // Most turns prove nothing of an actor the guest holds, nor anything their holders did not hold already.
    let vouches = !given.vouched.is_empty();
    if vouches {
        hold_to_vouches(given, turn, hosted)?;
    }
    let relies = !given.relied.is_empty();
    if relies {
        hand_relied(given, turn, hosted)?;
    }

    Ok(())
}

/// Hands `hosted` what the proofs `given` holds that the call's `turn`th turn made rely on, each held by its holder
/// (ADR-0054): kept out of line, as most turns make none their holders did not hold already.
///
/// # Errors
///
/// [`FalseRely`] when a proof names a holder the turn does not speak for.
#[cold]
#[inline(never)]
pub(super) fn hand_relied(given: &mut Given, turn: u32, hosted: &mut Hosted<'_>) -> Result<(), FalseRely> {
    for ReliedIn { by, on, read, from, to, .. } in given.relied.extract_if(.., |relied| relied.turn == turn) {
        let written = given.relied_bytes.get(from..to).ok_or(FalseRely)?;
        let relying = Relying::read_all(written).ok_or(FalseRely)?;
        hosted.rely((by, on), (ProtocolId::written(written), read), relying)?;
    }

    Ok(())
}

/// Holds the guest to each proof the call's `turn`th turn vouched it checked itself, and each read its host took as kept
/// before it knew the type of the read's actor, as `given` notes them, and relies on each actor for its protocol, held
/// by the proof's holder, through `hosted`, which checks the actor is one the guest proves on its own, or, of a read,
/// that it was spawned in the turn or never stood up, and that its type keeps every reliance (ADR-0054). Kept out of
/// line, as most turns prove nothing of the actors a guest proves on its own, nor read one their host gave a seat.
///
/// # Errors
///
/// [`FalseRely`] when a proof's protocol does not read back, or the proof does not hold: what was relied on for the
/// turn is let go of with it.
#[cold]
#[inline(never)]
pub(super) fn hold_to_vouches(given: &mut Given, turn: u32, hosted: &mut Hosted<'_>) -> Result<(), FalseRely> {
    for Vouched { by, on, wrote, checked, .. } in given.vouched.extract_if(.., |vouched| vouched.turn == turn) {
        let Wrote::Kept { from, to } = wrote else {
            return Err(FalseRely);
        };
        let written = given.vouched_bytes.get(from..to).ok_or(FalseRely)?;
        let relying = Relying::read_all(written).ok_or(FalseRely)?;
        let protocol = ProtocolId::written(written);
        match checked {
            Checked::ByGuest => hosted.rely_on_own((by, on), protocol, relying)?,
            Checked::Deferred => hosted.rely_on_deferred((by, on), protocol, relying)?,
        }
    }

    Ok(())
}

/// Holds the guest to what its turn, the one after `before` among the call's that `head` heads in `data`, asked of the
/// program's lifecycle, up to `ends`, adding each to `hosted` (ADR-0020). Kept out of line, as most turns ask nothing
/// of it.
///
/// # Errors
///
/// [`Broke::Garbled`] when a record does not read back. A false ask is the turn's fault, [`FalseStage`].
#[cold]
#[inline(never)]
pub(super) fn hold_to_stages(
    data: &[u8],
    head: &OutHead,
    before: TurnEnds,
    ends: TurnEnds,
    hosted: &mut Hosted<'_>,
) -> Result<Result<(), Fault>, Broke> {
    let last = head.ran.checked_sub(1).ok_or(Broke::Garbled)?;
    let all = record(data, head.turns_at, last, TurnEnds::BYTES).and_then(TurnEnds::read).ok_or(Broke::Garbled)?;
    let stages_at = head.stages_at(all.watches, all.claims, all.holds).ok_or(Broke::Garbled)?;
    for index in before.stages..ends.stages {
        let stage = record(data, stages_at, index, StageRecord::BYTES).and_then(StageRecord::read);
        let StageRecord { by, asked } = stage.ok_or(Broke::Garbled)?;
        let is_false = hosted.stage(by, asked).is_err();
        if is_false {
            return Ok(Err(Fault::new(&FalseStage).unwrap_or_else(|_| Broke::Garbled.fault())));
        }
    }

    Ok(Ok(()))
}
