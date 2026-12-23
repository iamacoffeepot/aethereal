//! Replaying guest spawn and birth records.

use super::super::actor::{Guest, Lives, Ran};
use super::super::answering::Given;
use super::super::instance::Holdings;
use super::super::{Code, NO_HANDLE, Running};
use super::sends::carried_pins;
use super::{lying, record};

use aethereal_actor::records::{Kept, Keying, OutHead, SpawnRecord, StoodRecord, TurnEnds};
use aethereal_actor::{Broke, Hosted, Seated, Unspawned};
use aethereal_data::{Budget, KeyName, from_bytes};

/// Hands `hosted` the children of other code `given` holds that the call's `turn`th turn spawned, the first it holds:
/// kept out of line, as most turns spawn none.
///
/// # Errors
///
/// [`Broke::Garbled`] when the turn spawned no such child.
#[cold]
#[inline(never)]
pub(super) fn hand_births(given: &mut Given, turn: u32, hosted: &mut Hosted<'_>) -> Result<(), Broke> {
    while let Some((spawned_in, _)) = given.births.front()
        && *spawned_in == turn
    {
        let (_, birth) = given.births.pop_front().ok_or(Broke::Garbled)?;
        birth.hand(hosted).ok_or(Broke::Garbled)?;
    }

    Ok(())
}

/// Hands `hosted` the spawns a turn recorded, from the first after those `before` ends at to the last `ends` does, each
/// seat taken from those `given` holds: of the guest's own code, or of other code the host began for it. Answers
/// whether each was declared: a spawn the spawner's declaration does not list stops the rest, and fails the turn
/// (ADR-0022).
///
/// # Errors
///
/// [`Broke::Garbled`] when a record does not read back, or names what the call did not make.
pub(super) fn spawn(
    data: &[u8],
    code: &Code,
    head: &OutHead,
    before: TurnEnds,
    ends: TurnEnds,
    given: &mut Given,
    hosted: &mut Hosted<'_>,
) -> Result<bool, Broke> {
    for index in before.spawns..ends.spawns {
        let spawn = record(data, head.spawns_at, index, SpawnRecord::BYTES)
            .and_then(SpawnRecord::read)
            .ok_or(Broke::Garbled)?;
        let foreign = given.births.iter().find_map(|(_, birth)| birth.code_in(spawn.seat));
        let from = match foreign {
            Some(from) => from,
            None => aethereal_actor::Code::Blob(
                code.types[code.made_of(spawn.kind).ok_or(Broke::Garbled)?.0 as usize].clone(),
            ),
        };
        let is_kind = from.declared().id() == spawn.kind;
        if !is_kind {
            return Err(Broke::Garbled);
        }
        let key = match spawn.key {
            Keying::Singleton => None,
            Keying::Keyed(key) => {
                let key = lying(data, key).and_then(|key| from_bytes::<KeyName>(key, &mut Budget::new(1 << 10)).ok());
                Some(key.ok_or(Broke::Garbled)?)
            }
        };
        let seat = given.seats.iter().position(|seat| *seat == spawn.seat).ok_or(Broke::Garbled)?;
        given.seats.remove(seat);
        match hosted.spawn(spawn.by, from, key, spawn.seat) {
            Ok(_) => {}
            Err(Unspawned::Unadmitted) => return Ok(false),
            Err(Unspawned::Garbled) => return Err(Broke::Garbled),
        }
    }

    Ok(true)
}

/// Stands up, in `hosted`, the children that began in a turn, from the first after those `before` ends at to the
/// last `ends` does, each kept in the instance, the one `living` numbers, added to the actors `living` holds, and the
/// seat of each the guest dropped put back in `handed`.
///
/// # Errors
///
/// Why the call broke, as a record does not read back or names what the call did not make, or a child taken out
/// refers to a blob the call was not given.
#[allow(clippy::too_many_arguments, reason = "what a replay reads and what it hands back to, each its own")]
pub(super) fn stand(
    data: &[u8],
    running: &Running,
    head: &OutHead,
    before: TurnEnds,
    ends: TurnEnds,
    given: &mut Given,
    holdings: &Holdings,
    (instance, actors): (u64, &mut Vec<Seated>),
    hosted: &mut Hosted<'_>,
) -> Result<(), Broke> {
    let handed = &mut given.seats;
    for index in before.stood..ends.stood {
        let stood =
            record(data, head.stood_at, index, StoodRecord::BYTES).and_then(StoodRecord::read).ok_or(Broke::Garbled)?;
        let me = stood.me;
        let (by, declared) = hosted.spawned(me).ok_or(Broke::Garbled)?;
        let is_above = by == stood.above;
        if !is_above {
            return Err(Broke::Garbled);
        }
        let lives = match stood.held {
            // A child of other code was handed to the engine with what its `begin` asked for.
            Kept::Elsewhere => continue,
            // A child the guest dropped, as the turn that stood it up failed, is not handed to the engine.
            Kept::Here { handle: NO_HANDLE } => {
                handed.push(me.seat);
                continue;
            }
            Kept::Here { handle } => {
                actors.push(me);
                Lives::In { handle, instance }
            }
            Kept::Out { state } => {
                let state = lying(data, state).ok_or(Broke::Garbled)?;
                let carried = carried_pins(state, holdings, &given.offered)?;
                Lives::Out { state: state.to_vec(), carried }
            }
        };
        let (running, ran, given) = (running.clone(), Ran::Nothing, Given::default());
        let runs = Guest { running, me, lives, declared, ran, given };
        hosted.stand(me, Box::new(runs)).ok_or(Broke::Garbled)?;
    }

    Ok(())
}
