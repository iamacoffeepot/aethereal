//! A publish's group: the blobs one publish makes the head of every kind their modules make, under one number, the live
//! holders outside it that keep it from being published, and, once it is, those that keep its guests from moving
//! (ADR-0054).
//!
//! The group is the guests that move with it, those behind the heads it moves: each running guest of its kinds that
//! runs another blob than its kind's new head. A guest that already runs that blob does not move, so it is outside the
//! group, whether it ran the blob before the publish or was stood up on the head since. Each reliance on one of them
//! that its type's new code does not keep, as a move asks it (`kept_by`), is held by some number of live holders, which
//! the table counts on the guest. The holders inside the group are tallied from the table's copies of the group's own
//! guests' holder sets, so the check costs in proportion to the group, and a count above its tally is a holder outside
//! it, which no move of the group alone proves again. The copies of every holder's set are scanned only to name those
//! holders, once the publish is refused.

use crate::{
    Bytes, Declared, DeclaredRef, Dependent, Guests, HeldBy, LiveGuest, Refused, Reliance, Relying, Table, Unkept,
};
use aethereal_data::{ActorId, KindId, KindName};
use alloc::collections::btree_map::Entry;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::vec::Vec;

/// A publish's group of blobs as their host holds their code: each kind their modules make, with the blob that makes
/// it and what the type it makes of it declares (ADR-0054).
pub struct Group {
    heads: BTreeMap<KindName, Making>,
}

/// A kind's head as a group would make it: the blob, and what the type the blob makes of the kind declares.
struct Making {
    blob: Bytes,
    made: DeclaredRef,
}

/// A reliance on one guest, by the guest's id and the reliance's order among reliances: what the holders inside a group
/// are tallied under, and a blocked reliance is found by.
type Held = (u64, (u64, u64, bool));

impl Group {
    /// The group of `blobs`, as `guests` holds their code.
    ///
    /// # Errors
    ///
    /// [`Refused::NotMade`] when it has no blob, or one is no code or makes no actor type, and [`Refused::Twice`] when
    /// two of its blobs make one kind.
    pub fn of(guests: &dyn Guests, blobs: &[Bytes]) -> Result<Self, Refused> {
        if blobs.is_empty() {
            return Err(Refused::NotMade);
        }
        let mut heads = BTreeMap::new();
        for blob in blobs {
            let types = guests.types(blob.id()).ok_or(Refused::NotMade)?;
            if types.is_empty() {
                return Err(Refused::NotMade);
            }
            for made in types.iter() {
                match heads.entry(made.name().clone()) {
                    Entry::Vacant(vacant) => {
                        vacant.insert(Making { blob: blob.clone(), made: made.clone() });
                    }
                    Entry::Occupied(taken) => return Err(Refused::Twice(taken.key().clone())),
                }
            }
        }

        Ok(Self { heads })
    }

    /// Refuses the group while a guest behind a head it moves is relied on, for what its type's new code does not
    /// keep, by a live holder outside it, as `table` held them when the step began (ADR-0054). It asks what a move asks
    /// (`kept_by`), so it refuses exactly what the move would park on: a guest that already runs the blob its kind's
    /// head becomes does not move, so it is outside the group, as a native holder always is.
    ///
    /// # Errors
    ///
    /// [`Refused::Dependents`], naming each such holder, sorted by path, with the kinds of those reliances.
    pub fn admit(&self, table: &dyn Table) -> Result<(), Refused> {
        let mut moving = Vec::new();
        for (kind, making) in &self.heads {
            table.guests_of(kind, &mut |guest| {
                if guest.blob != making.blob.id() {
                    moving.push((guest, making.made.as_declared()));
                }
            });
        }
        let inside: BTreeSet<u64> = moving.iter().map(|(guest, _)| guest.id.bits()).collect();
        let tally = tally(&moving, &inside);

        let mut blocked: BTreeSet<Held> = BTreeSet::new();
        for (guest, new) in &moving {
            let blocking = guest.reliances.all().iter().filter(|reliance| blocks(guest.id, reliance, new, &tally));
            blocked.extend(blocking.map(|reliance| held(guest.id, reliance.relying)));
        }
        if blocked.is_empty() {
            return Ok(());
        }

        Err(Refused::Dependents(dependents(table, &inside, &blocked)))
    }

    /// Each kind's head as the group makes it, sorted by kind: what its publish asks for.
    pub fn into_heads(self) -> Vec<(KindName, Bytes)> {
        self.heads.into_iter().map(|(kind, making)| (kind, making.blob)).collect()
    }
}

/// The first reliance on a guest of a group that its new code does not keep and a live holder outside the group holds,
/// with where the guest is among `moving` and that holder, as `table` holds them between steps: none when the group may
/// move (ADR-0054). The group is the guests `moving`, those behind their kinds' heads, each with what the type of its
/// kind's head declares, and its guests and their reliances are read in order, so the same table names the same
/// reliance. A reliance whose every holder is a guest of the group that moves with it is left out: they move too, and
/// hold what they move with. Any other holder is outside the group and took it since the publish was checked, as a
/// guest stood up on its kind's head since then can: it does not move, so no move of the group proves it again.
#[must_use]
pub fn unkept(table: &dyn Table, moving: &[(LiveGuest<'_>, &Declared)]) -> Option<(usize, Unkept)> {
    let inside: BTreeSet<u64> = moving.iter().map(|(guest, _)| guest.id.bits()).collect();
    let tally = tally(moving, &inside);

    moving.iter().enumerate().find_map(|(at, (guest, new))| {
        let reliance = guest.reliances.all().iter().find(|reliance| blocks(guest.id, reliance, new, &tally))?;
        let by = holder_outside(table, &inside, guest.id, reliance.relying);

        Some((at, Unkept { relying: reliance.relying, by }))
    })
}

/// Whether `reliance`, on the guest `on` stands for, is one that its new code, whose type declares `new`, does not keep
/// and a holder outside the group holds: one beyond the holders inside it, whom `tally` counts.
fn blocks(on: ActorId, reliance: &Reliance, new: &Declared, tally: &BTreeMap<Held, u32>) -> bool {
    let unkept = !reliance.relying.kept_by(new);
    let inside_holders = tally.get(&held(on, reliance.relying)).copied().unwrap_or(0);
    let is_held_outside = reliance.holders > inside_holders;

    unkept && is_held_outside
}

/// The live holder outside the group, whose guests' ids are `inside`, that relies on the guest `on` stands for for
/// `relying`, first by path, as the table's copies of the holders' sets name them: one that has ended, whose release is
/// still to be folded, when none does. Read only to name it, once a group is parked.
fn holder_outside(table: &dyn Table, inside: &BTreeSet<u64>, on: ActorId, relying: Relying) -> HeldBy {
    let mut holders = Vec::new();
    table.holders(&mut |holder, holding| {
        let is_outside = !inside.contains(&holder.bits());
        let holds = holding.contains(&(on, relying));
        if is_outside && holds {
            holders.push(holder);
        }
    });

    holders.into_iter().filter_map(|holder| table.path_of(holder)).min().map_or(HeldBy::Ended, HeldBy::Actor)
}

/// How many holders inside the group, the guests `moving`, whose ids are `inside`, hold each reliance on a guest of the
/// group, as the table's copies of their sets hold them.
fn tally(moving: &[(LiveGuest<'_>, &Declared)], inside: &BTreeSet<u64>) -> BTreeMap<Held, u32> {
    let mut tally = BTreeMap::new();
    let holding = moving.iter().flat_map(|(guest, _)| guest.holding);
    for &(on, relying) in holding.filter(|(on, _)| inside.contains(&on.bits())) {
        *tally.entry(held(on, relying)).or_insert(0_u32) += 1;
    }

    tally
}

/// Each live holder outside the group, whose guests' ids are `inside`, that holds a reliance of `blocked`, with the
/// kinds of those it holds, as the table's copies of the holders' sets name them: sorted by path, each holder's kinds
/// sorted.
fn dependents(table: &dyn Table, inside: &BTreeSet<u64>, blocked: &BTreeSet<Held>) -> Vec<Dependent> {
    let mut holders = Vec::new();
    table.holders(&mut |holder, holding| {
        if inside.contains(&holder.bits()) {
            return;
        }
        let blocking = holding.iter().filter(|&&(on, relying)| blocked.contains(&held(on, relying)));
        let kinds: BTreeSet<KindId> = blocking.map(|(_, relying)| relying.kind).collect();
        if !kinds.is_empty() {
            holders.push((holder, kinds));
        }
    });
    let mut dependents: Vec<Dependent> = holders
        .into_iter()
        .filter_map(|(holder, kinds)| {
            Some(Dependent { holder: table.path_of(holder)?, kinds: kinds.into_iter().collect() })
        })
        .collect();
    dependents.sort_by(|one, other| one.holder.cmp(&other.holder));

    dependents
}

/// The reliance `relying` on the guest `on` stands for, as a group tallies it.
const fn held(on: ActorId, relying: Relying) -> Held {
    (on.bits(), relying.order())
}
