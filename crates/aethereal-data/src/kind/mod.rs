//! Kinds: plain data with a name (ADR-0006).

mod id;
mod key;
pub mod layout;
mod module;
mod name;
#[cfg(test)]
pub mod samples;

pub use id::KindId;
pub use key::KindKey;
pub use module::{LISTED_BYTES, listed};
pub use name::KindName;

use crate::Schema;

/// A described type with a name (ADR-0006).
///
/// A reference names each kind of its protocol by its [`KEY`](Self::KEY). The derive keys a kind with no parameters by
/// its name, which stands for it alone, so a kind may hold a reference to a protocol that takes it: its id does not
/// need its own. Any other kind is keyed by its id, the trait's default.
pub trait Kind: Schema {
    /// The kind's name.
    const NAME: KindName;
    /// What a reference names the kind by: its id, unless its name stands for it alone (ADR-0006).
    const KEY: KindKey = KindKey::id(KindId::of::<Self>());
}

/// A value as the tuple of kinds it is: a kind is one, `()` none. What a handler of mail returns is read so, as the one
/// kind it answers with or none (ADR-0059).
///
/// It is written here, beside `Kind`, as only the crate that owns `Kind` can say that `()` is none: a crate above could
/// not implement one trait for both `()` and every kind, since this crate could implement `Kind` for `()`.
pub trait IntoKinds {
    /// The kinds, as a tuple: `(K,)` for a kind `K`, `()` for `()`.
    type Kinds;

    /// The value as its kinds.
    fn into_kinds(self) -> Self::Kinds;
}

impl<K: Kind> IntoKinds for K {
    type Kinds = (K,);

    fn into_kinds(self) -> (K,) {
        (self,)
    }
}

impl IntoKinds for () {
    type Kinds = ();

    fn into_kinds(self) {}
}
