//! The kinds a program holds: those its native actor types handle or answer, under each kind's key, gathered from what
//! the types declare, so a guest's module built with another layout of one is refused as it is put (ADR-0006,
//! ADR-0054).
//!
//! Only these are protected, and they are all that need to be: a guest holds a reference proven for a native actor
//! only for kinds the actor handles or answers, and a reference decoded from mail names a named kind by its key, so a
//! guest built with another layout under the same name would take the proof as made for its own layout. A kind a
//! native only sends reaches a guest of another layout under another id, and goes unhandled, never misread.

#[cfg(test)]
mod tests;

use crate::section::kinds::BuiltWith;
use crate::{Declared, Handler, KindIdentity, Unfit};
use aethereal_data::{KindId, KindKey};
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::vec;

/// The kinds a program holds: each kind its native actor types handle or answer, under its key, from each type the
/// program composes, as a root or a type it keeps by name, and every type each spawns, however deep (ADR-0054).
#[derive(Debug, Clone, Default)]
pub struct ProgramKinds {
    /// Each kind held, under its key: one layout under each named kind's name (ADR-0006).
    by_key: BTreeMap<KindKey, KindIdentity>,
    /// The id of each type walked, so a type reached again, as one that spawns its own type is, is walked once.
    walked: BTreeSet<KindId>,
}

impl ProgramKinds {
    /// Whether the native type `declared` has been walked, and with it every type it spawns.
    #[must_use]
    pub fn holds(&self, declared: &Declared) -> bool {
        self.walked.contains(&declared.id())
    }

    /// Holds the kinds the native type `declared` handles or answers, and those of every type it spawns, however deep,
    /// each type walked once.
    ///
    /// # Panics
    ///
    /// Panics when the program is built with two layouts of one named kind: two ids under one key, which ADR-0006 rules
    /// out, as a name stands for one kind.
    pub fn hold(&mut self, declared: &'static Declared) {
        let mut walking = vec![declared];
        while let Some(declared) = walking.pop() {
            let is_new = self.walked.insert(declared.id());
            if !is_new {
                continue;
            }
            for kind in declared.handlers().iter().flat_map(Handler::kinds) {
                self.add(*kind);
            }
            walking.extend(declared.spawned());
        }
    }

    /// Holds `kind` under its key.
    fn add(&mut self, kind: KindIdentity) {
        let held = *self.by_key.entry(kind.key()).or_insert(kind);

        assert!(
            held.id() == kind.id(),
            "the program is built with two layouts of the named kind {}: a name stands for one kind (ADR-0006)",
            kind.name(),
        );
    }

    /// Admits a module built with the kinds `built`: refused when it was built with another layout of a named kind the
    /// program holds, a pair its section lists under a key the program holds with another id. A pair under a key the
    /// program does not hold is the module's own.
    ///
    /// # Errors
    ///
    /// [`Unfit::OtherLayout`], naming the first such kind, by key, as the program names it.
    pub fn admit(&self, built: &BuiltWith) -> Result<(), Unfit> {
        for (key, id) in built.listed() {
            match self.by_key.get(&key) {
                Some(held) if held.id() != id => return Err(Unfit::OtherLayout(held.name().clone())),
                Some(_) | None => {}
            }
        }

        Ok(())
    }
}
