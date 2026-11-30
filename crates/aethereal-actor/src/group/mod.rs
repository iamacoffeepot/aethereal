//! A publish's group: the blobs one publish makes the head of every kind their modules make, under one number, and the
//! live holders outside it that keep it from being published (ADR-0054).
//!
//! The guests behind the heads a group moves are the running guests of its kinds, and they move with it. Each reliance
//! on one of them for a kind the group drops is held by some number of live holders, which the table counts on the
//! guest. The holders inside the group are tallied from the table's copies of the group's own guests' holder sets, so
//! the check costs in proportion to the group, and a count above its tally is a holder outside it, which no move of the
//! group alone proves again. The copies of every holder's set are scanned only to name those holders, once the publish
//! is refused.

#[cfg(test)]
mod tests;

use crate::{Bytes, Declared, Dependent, Guests, LiveGuest, Refused, Relying, Role, Table};
use aethereal_data::{ActorId, KindId, KindName};
use alloc::collections::btree_map::Entry;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::vec::Vec;
use core::ptr;

/// A publish's group of blobs as their host holds their code: each kind their modules make, with the blob that makes
/// it and what the type it makes of it declares (ADR-0054).
pub struct Group {
    heads: BTreeMap<KindName, Making>,
}

/// A kind's head as a group would make it: the blob, and what the type the blob makes of the kind declares.
struct Making {
    blob: Bytes,
    made: &'static Declared,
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
            for &made in types.iter() {
                match heads.entry(made.name().clone()) {
                    Entry::Vacant(vacant) => {
                        vacant.insert(Making { blob: blob.clone(), made });
                    }
                    Entry::Occupied(taken) => return Err(Refused::Twice(taken.key().clone())),
                }
            }
        }

        Ok(Self { heads })
    }

    /// Refuses the group while a guest behind a head it moves is relied on, for a kind the group drops, by a live
    /// holder outside it, as `table` held them when the step began (ADR-0054). A native holder is never in a group.
    ///
    /// # Errors
    ///
    /// [`Refused::Dependents`], naming each such holder, sorted by path, with those kinds.
    pub fn admit(&self, table: &dyn Table) -> Result<(), Refused> {
        let mut moving = Vec::new();
        for (kind, making) in &self.heads {
            table.guests_of(kind, &mut |guest| moving.push((guest, making.made)));
        }
        let inside: BTreeSet<u64> = moving.iter().map(|(guest, _)| guest.id.bits()).collect();
        let tally = tally(&moving, &inside);

        // Each type the group replaces drops the same kinds, however many guests run it.
        let mut drops_of: BTreeMap<usize, Vec<KindId>> = BTreeMap::new();
        let mut blocked: BTreeSet<Held> = BTreeSet::new();
        for (guest, new) in &moving {
            let dropped = drops_of
                .entry(ptr::from_ref(guest.declared).addr())
                .or_insert_with(|| drops(guest.declared, new).collect());
            for reliance in guest.reliances.all() {
                let held = held(guest.id, reliance.relying);
                let is_dropped = dropped.contains(&reliance.relying.kind);
                let inside_holders = tally.get(&held).copied().unwrap_or(0);
                let is_held_outside = reliance.holders > inside_holders;
                if is_dropped && is_held_outside {
                    blocked.insert(held);
                }
            }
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

/// How many holders inside the group, the guests `moving`, whose ids are `inside`, hold each reliance on a guest of the
/// group, as the table's copies of their sets hold them.
fn tally(moving: &[(LiveGuest<'_>, &'static Declared)], inside: &BTreeSet<u64>) -> BTreeMap<Held, u32> {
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

/// Each kind the type `old` handles that `new` no longer handles, or answers with a kind `old` did not answer it with:
/// what a group drops of a type it replaces (ADR-0054). Only mail of a kind counts, as only a kind a type lists is one a
/// reference to it may be proven for (ADR-0016).
fn drops(old: &'static Declared, new: &'static Declared) -> impl Iterator<Item = KindId> {
    old.handlers().iter().filter_map(move |handler| {
        let Role::Kind(kind) = handler.role() else {
            return None;
        };
        let keeps = match new.answers_to(kind) {
            None => false,
            Some(answer) if answer.is_nothing() => true,
            Some(answer) => answer == handler.answer(),
        };

        (!keeps).then_some(kind)
    })
}
