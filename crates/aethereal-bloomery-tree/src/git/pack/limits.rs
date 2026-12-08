//! `PackLimits`: the bounds a pack is read within, against malformed packs, zlib bombs, and delta bombs (ADR-0068).

use super::PackFormatError;

/// The bounds [`decode_pack`](super::decode_pack) reads a pack within (ADR-0068).
///
/// Every size is checked before the bytes it declares are allocated, so a pack that declares more than these allow is
/// refused without being inflated: an entry's declared size against `max_object_bytes`, every entry's inflated bytes
/// and every delta's result together against `max_total_bytes`, and an entry inflating past its declared size is
/// stopped one byte beyond it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PackLimits {
    /// The most objects a pack may hold.
    pub max_objects: u32,
    /// The most bytes one object, or one entry's inflated delta, may hold.
    pub max_object_bytes: usize,
    /// The most bytes every entry's inflated data and every delta's result may hold together.
    pub max_total_bytes: usize,
    /// The most deltas a chain from a whole object may hold.
    pub max_delta_depth: u32,
}

impl Default for PackLimits {
    /// A million objects of at most 64 MiB, 512 MiB in all, in delta chains of at most 50: Git's own default depth.
    fn default() -> Self {
        Self { max_objects: 1_000_000, max_object_bytes: 64 << 20, max_total_bytes: 512 << 20, max_delta_depth: 50 }
    }
}

/// The bytes a pack's reading has taken of its `max_total_bytes`.
pub(super) struct Budget {
    used_bytes: usize,
    max_total_bytes: usize,
}

impl Budget {
    /// A budget with nothing taken of `limits`'s total.
    pub(super) const fn new(limits: &PackLimits) -> Self {
        Self { used_bytes: 0, max_total_bytes: limits.max_total_bytes }
    }

    /// The bytes left.
    pub(super) const fn remaining_bytes(&self) -> usize {
        self.max_total_bytes - self.used_bytes
    }

    /// Takes `bytes` for the entry at `offset`: refused when fewer are left.
    pub(super) fn take(&mut self, bytes: usize, offset: usize) -> Result<(), PackFormatError> {
        if bytes > self.remaining_bytes() {
            return Err(PackFormatError::TotalTooLarge { offset, max_total_bytes: self.max_total_bytes });
        }

        self.used_bytes += bytes;
        Ok(())
    }
}
