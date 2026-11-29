//! A kind's key and id, computed where the kind is defined, and written into a guest's module (ADR-0006, ADR-0054).
//!
//! Built for a guest, each kind with no parameters writes its key and then its id, each 8 bytes, little-endian, into
//! the module's section `aethereal.kinds` from a static of its own. The linker joins every same-named section of the
//! objects it links, in the order it takes them, so the section is a run of whole pairs with no count and no order,
//! and a kind two types declare is written twice: a host reads it as a set. A guest is linked with fat LTO, which loads
//! every crate the guest names into one object, so every kind of those crates is listed, whether or not its code is
//! reached.

use super::{Kind, KindId};

/// How many bytes one kind takes in a module's `aethereal.kinds` section: its key, then its id.
pub const LISTED_BYTES: usize = 16;

/// The bytes a guest's module lists the kind `K` by: its key, then its id, each as plain data writes it (ADR-0002).
/// What `__kind_id!` writes, and what a host reads a module's section against.
#[doc(hidden)]
#[must_use]
pub const fn listed<K: Kind>() -> [u8; LISTED_BYTES] {
    let key = K::KEY.plain_bytes();
    let id = KindId::of::<K>().plain_bytes();
    let mut pair = [0; LISTED_BYTES];
    let mut at = 0;
    while at < key.len() {
        pair[at] = key[at];
        pair[key.len() + at] = id[at];
        at += 1;
    }

    pair
}

/// Computes the id of the kind `$kind`, so a kind whose id cannot be computed stops the build where it is defined,
/// and, built for a guest, writes its key and id into the module's `aethereal.kinds` section. `#[derive(Plain)]` and
/// `#[derive(Bound)]` call it for each type `#[kind]` names that has no parameters.
///
/// It is defined twice, as this crate is built for a guest or not, so the derive never knows the target.
#[cfg(all(feature = "guest", target_family = "wasm"))]
#[doc(hidden)]
#[macro_export]
macro_rules! __kind_id {
    ($kind:ty) => {
        const _: () = {
            #[unsafe(link_section = "aethereal.kinds")]
            #[used]
            static LISTED: [u8; $crate::LISTED_BYTES] = $crate::__listed::<$kind>();
        };
    };
}

/// Computes the id of the kind `$kind`, so a kind whose id cannot be computed stops the build where it is defined.
/// Built for anything but a guest, nothing is written.
#[cfg(not(all(feature = "guest", target_family = "wasm")))]
#[doc(hidden)]
#[macro_export]
macro_rules! __kind_id {
    ($kind:ty) => {
        const _: $crate::KindId = $crate::KindId::of::<$kind>();
    };
}
