//! A publish's group: the blobs one publish makes the head of every kind their modules make, under one number, and the
//! modules outside it, with guests running, that keep it from being published (ADR-0054).

#[cfg(test)]
mod tests;

use crate::{AnsweredWith, Bytes, Declared, Dependent, Guests, Module, Refused, Role, Table};
use aethereal_data::{KindId, KindKey, KindName};
use alloc::collections::btree_map::Entry;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::vec::Vec;
use core::ptr;

/// A publish's group of blobs as their host holds their code: each kind their modules make, with the blob that makes
/// it and what the type it makes of it declares, and each module (ADR-0054).
pub struct Group {
    heads: BTreeMap<KindName, Making>,
    modules: Vec<Module>,
}

/// A kind's head as a group would make it: the blob, and what the type the blob makes of the kind declares.
struct Making {
    blob: Bytes,
    made: &'static Declared,
}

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
        let mut modules = Vec::with_capacity(blobs.len());
        for blob in blobs {
            let module = guests.module(blob.id()).ok_or(Refused::NotMade)?;
            if module.made.is_empty() {
                return Err(Refused::NotMade);
            }
            for &made in module.made.iter() {
                match heads.entry(made.name().clone()) {
                    Entry::Vacant(vacant) => {
                        vacant.insert(Making { blob: blob.clone(), made });
                    }
                    Entry::Occupied(taken) => return Err(Refused::Twice(taken.key().clone())),
                }
            }
            modules.push(module);
        }

        Ok(Self { heads, modules })
    }

    /// Refuses the group while modules outside it have guests running, as `table` held them when the step began, and
    /// were built with a kind the group drops, or with another layout of a named kind its modules are built with, as
    /// `guests` holds their code (ADR-0054). A running guest of a kind the group makes is in the group: its module's
    /// own guests never keep it from being published.
    ///
    /// # Errors
    ///
    /// [`Refused::Dependents`], naming each such module, sorted by hash, with those kinds.
    pub fn admit(&self, guests: &dyn Guests, table: &dyn Table) -> Result<(), Refused> {
        // Each type once, however many guests run it.
        let mut running = BTreeMap::new();
        table.guests(&mut |declared| {
            running.insert(ptr::from_ref(declared).addr(), declared);
        });
        let mut dropped = BTreeSet::new();
        let mut outside = BTreeMap::new();
        for declared in running.into_values() {
            match self.heads.get(declared.name()) {
                Some(making) => dropped.extend(drops(declared, making.made)),
                None => outside.extend(guests.module_of(declared).map(|module| (module.hash, module))),
            }
        }
        if outside.is_empty() {
            return Ok(());
        }

        let layouts = self.layouts();
        let dependents: Vec<Dependent> = outside
            .into_values()
            .filter_map(|module| {
                let kinds = depends(&module, &dropped, &layouts);

                (!kinds.is_empty()).then_some(Dependent { module: module.hash, kinds })
            })
            .collect();
        if dependents.is_empty() {
            return Ok(());
        }

        Err(Refused::Dependents(dependents))
    }

    /// Each kind's head as the group makes it, sorted by kind: what its publish asks for.
    pub fn into_heads(self) -> Vec<(KindName, Bytes)> {
        self.heads.into_iter().map(|(kind, making)| (kind, making.blob)).collect()
    }

    /// Each layout the group's modules were built with under each named kind's name.
    fn layouts(&self) -> BTreeMap<KindKey, BTreeSet<KindId>> {
        let mut layouts: BTreeMap<KindKey, BTreeSet<KindId>> = BTreeMap::new();
        for (key, id) in self.modules.iter().flat_map(|module| module.built_with.listed()) {
            layouts.entry(key).or_default().insert(id);
        }

        layouts
    }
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
            Some(AnsweredWith::Nothing) => true,
            Some(answer) => answer == handler.answer(),
        };

        (!keeps).then_some(kind)
    })
}

/// Each kind `module` was built with that the group drops, of `dropped`, or under a name the group's modules were built
/// with in another layout, of `layouts`, sorted: none when it does not depend on the group.
fn depends(module: &Module, dropped: &BTreeSet<KindId>, layouts: &BTreeMap<KindKey, BTreeSet<KindId>>) -> Vec<KindId> {
    let built = &module.built_with;
    let drops = dropped.iter().copied().filter(|&kind| built.contains(kind));
    let others = built
        .listed()
        .filter(|(key, id)| layouts.get(key).is_some_and(|ids| ids.iter().any(|other| other != id)))
        .map(|(_, id)| id);
    let kinds: BTreeSet<KindId> = drops.chain(others).collect();

    kinds.into_iter().collect()
}
