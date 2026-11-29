//! What a reference names a kind by (ADR-0006).

use super::{KindId, KindName};
use crate::{Fnv, Key, Plain};

/// What a reference names a kind by: for a named kind, a hash of its name alone, which does not depend on its layout,
/// and for any other kind its id (ADR-0006).
///
/// A kind of a type with no parameters is named: its name stands for it alone, and the derive keys it by its name. A
/// generic kind, or one whose `Kind` is written by hand, is keyed by its id. A key's value is private, as an id's is.
#[derive(Debug, Clone, Copy, Hash, Plain, Key)]
pub struct KindKey(u64);

impl KindKey {
    /// Eight zero bytes: what a told kind's answer is written as, and the filler of an array of entries not yet written.
    pub(crate) const ZERO: Self = Self(0);

    /// The key of the named kind `name`: the hash of its name's UTF-8 bytes.
    ///
    /// ```rust
    /// use aethereal_data::{Kind, KindKey, Plain};
    ///
    /// #[derive(Plain)]
    /// #[kind(name = "aether.audio.note_on")]
    /// struct NoteOn {
    ///     pitch: u8,
    /// }
    ///
    /// assert_eq!(NoteOn::KEY, KindKey::name(&NoteOn::NAME));
    /// ```
    #[must_use]
    pub const fn name(name: &KindName) -> Self {
        Self(Fnv::new().bytes(name.bytes()).finish())
    }

    /// The key of a kind that is not named: its id.
    #[must_use]
    pub const fn id(id: KindId) -> Self {
        Self(id.bits())
    }

    /// The key's bytes as plain data writes them (ADR-0002), for a writer that runs in a constant: a guest's section of
    /// what it makes (ADR-0015).
    #[must_use]
    pub const fn plain_bytes(self) -> [u8; 8] {
        self.0.to_le_bytes()
    }

    /// Whether it is `other`, compared where a constant is made.
    #[must_use]
    pub const fn same(self, other: Self) -> bool {
        self.0 == other.0
    }

    /// Its 64 bits, for the order a set of kinds is read and hashed in (ADR-0006, ADR-0016): never handed out of this
    /// crate.
    pub(crate) const fn bits(self) -> u64 {
        self.0
    }
}
