//! A kind as the program's own code is built with it: its name, its key, and its id (ADR-0006), as a native type
//! declares each kind it handles or answers, which are the kinds the program holds (ADR-0054).

use aethereal_data::{Kind, KindId, KindKey, KindName};
use core::marker::PhantomData;

/// A kind as the program's own code is built with it: its name, the key a reference names it by, and its id, made
/// from its name and its layout (ADR-0006). A native type declares one for each kind it handles or answers, and those
/// are the kinds the program holds, under each key one layout (ADR-0054).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KindIdentity {
    name: &'static KindName,
    key: KindKey,
    id: KindId,
}

impl KindIdentity {
    /// The kind's name.
    #[must_use]
    pub const fn name(&self) -> &'static KindName {
        self.name
    }

    /// The key a reference names the kind by: its name's hash for a named kind, its id for any other (ADR-0006).
    #[must_use]
    pub const fn key(&self) -> KindKey {
        self.key
    }

    /// The kind's id, which holds its layout.
    #[must_use]
    pub const fn id(&self) -> KindId {
        self.id
    }
}

/// The identity of the kind `K`, held as a constant, so a declaration can refer to its name for as long as the program
/// runs.
pub(super) struct Identified<K>(PhantomData<fn() -> K>);

impl<K: Kind> Identified<K> {
    pub(super) const OF: KindIdentity = KindIdentity { name: &K::NAME, key: K::KEY, id: KindId::of::<K>() };
}
