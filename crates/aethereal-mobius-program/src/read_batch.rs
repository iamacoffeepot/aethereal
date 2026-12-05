//! Typed multi-kind artifact batch reads (ADR-0064, ADR-0065): build one [`ReadBatch`] across arbitrary [`Kind`]s,
//! fetch every referenced artifact in a single host round trip, and decode each slot back into its Rust type.

use crate::{ReadError, decode};
use aethereal_data::{Decode, Kind};
use aethereal_mobius_journal::{ErasedRef, Journaled, Ref};
use alloc::vec::Vec;
use core::mem;

/// A batch of typed artifact references of potentially different [`Kind`]s to read in one round trip.
///
/// Add single references with [`add`](Self::add) or slices with [`add_all`](Self::add_all), pass the batch to
/// [`Env::read_batch`](crate::Env::read_batch) (or `ReactorEnv::read_batch` / `ViewEnv::read_batch`), and decode each
/// returned handle from the [`FetchedBatch`].
#[derive(Debug, Default)]
pub struct ReadBatch {
    refs: Vec<ErasedRef>,
}

impl ReadBatch {
    /// An empty batch.
    #[must_use]
    pub const fn new() -> Self {
        Self { refs: Vec::new() }
    }

    /// How many artifact references are queued in the batch.
    #[must_use]
    pub fn len(&self) -> usize {
        self.refs.len()
    }

    /// Whether the batch holds no references.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.refs.is_empty()
    }

    /// Queues one typed reference `reference` and returns a single-use [`ReadSlot`] to decode it from the
    /// [`FetchedBatch`].
    pub fn add<K: Kind + Decode<Journaled>>(&mut self, reference: Ref<K>) -> ReadSlot<K> {
        let index = self.refs.len();
        self.refs.push(reference.erase());

        ReadSlot { index, reference }
    }

    /// Queues every reference in `refs` in order and returns a single-use [`ReadSlice`] to decode them from the
    /// [`FetchedBatch`].
    pub fn add_all<K: Kind + Decode<Journaled>>(&mut self, refs: &[Ref<K>]) -> ReadSlice<K> {
        let start = self.refs.len();
        self.refs.extend(refs.iter().map(|reference| reference.erase()));

        ReadSlice { start, refs: refs.to_vec() }
    }

    /// Consumes the batch into its wire-order erased references.
    #[must_use]
    pub fn into_refs(self) -> Vec<ErasedRef> {
        self.refs
    }
}

/// Single-use handle to one typed artifact slot queued in a [`ReadBatch`].
///
/// Intentionally not `Copy` or `Clone` so Rust's move semantics ensure each slot is taken once from
/// [`FetchedBatch::take`].
#[derive(Debug)]
pub struct ReadSlot<K> {
    index: usize,
    reference: Ref<K>,
}

/// Single-use handle to a contiguous slice of typed artifact slots queued in a [`ReadBatch`].
///
/// Intentionally not `Copy` or `Clone` so Rust's move semantics ensure each slice is taken once from
/// [`FetchedBatch::take_all`].
#[derive(Debug)]
pub struct ReadSlice<K> {
    start: usize,
    refs: Vec<Ref<K>>,
}

/// What the host returned for a [`ReadBatch`], decoded on demand via [`take`](Self::take) and
/// [`take_all`](Self::take_all).
#[derive(Debug)]
pub struct FetchedBatch {
    outcome: FetchOutcome,
}

/// Whether the host answered the batch with the expected number of slots.
#[derive(Debug)]
enum FetchOutcome {
    Answered(Vec<BatchSlot>),
    Unanswered,
}

/// Lifecycle state of one slot inside a [`FetchedBatch`].
#[derive(Debug)]
enum BatchSlot {
    Found(Vec<u8>),
    Missing,
    Taken,
}

impl FetchedBatch {
    /// Builds a [`FetchedBatch`] from the raw artifact bytes returned by the host for `expected` queued references.
    #[must_use]
    pub fn from_answered(expected: usize, artifacts: Option<Vec<Option<Vec<u8>>>>) -> Self {
        let Some(artifacts) = artifacts.filter(|artifacts| artifacts.len() == expected) else {
            return Self { outcome: FetchOutcome::Unanswered };
        };
        let slots = artifacts.into_iter().map(|payload| payload.map_or(BatchSlot::Missing, BatchSlot::Found)).collect();

        Self { outcome: FetchOutcome::Answered(slots) }
    }

    /// Takes and decodes the artifact queued as `slot`.
    #[allow(clippy::needless_pass_by_value, reason = "ReadSlot is intentionally single-use and consumed by take")]
    pub fn take<K: Kind + Decode<Journaled>>(&mut self, slot: ReadSlot<K>) -> Result<K, ReadError> {
        let FetchOutcome::Answered(slots) = &mut self.outcome else {
            return Err(ReadError::Unanswered);
        };
        let Some(entry) = slots.get_mut(slot.index) else {
            return Err(ReadError::Unanswered);
        };
        let erased = slot.reference.erase();
        match mem::replace(entry, BatchSlot::Taken) {
            BatchSlot::Found(bytes) => decode(&bytes).map_err(|error| ReadError::Decode { reference: erased, error }),
            BatchSlot::Missing => Err(ReadError::Missing(erased)),
            BatchSlot::Taken => Err(ReadError::Unanswered),
        }
    }

    /// Takes and decodes every artifact queued as `slice`, in order.
    pub fn take_all<K: Kind + Decode<Journaled>>(&mut self, slice: ReadSlice<K>) -> Vec<Result<K, ReadError>> {
        slice
            .refs
            .into_iter()
            .enumerate()
            .map(|(offset, reference)| self.take(ReadSlot { index: slice.start + offset, reference }))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::samples::{Doubled, Number};
    use aethereal_data::{DecodeError, Encode, Writer};
    use aethereal_mobius_journal::{Batch, Citations};
    use alloc::vec;

    fn encode_journaled<K: Kind + Encode<Journaled>>(value: &K) -> Vec<u8> {
        let mut cited = Vec::new();
        let mut writer = Writer::<Journaled>::new(Citations::new(&mut cited));
        assert_eq!(value.encode(&mut writer), Ok(()));
        writer.into_bytes()
    }

    #[test]
    fn mixed_kinds_single_slice_missing_and_decode_error_decode_in_order() {
        let mut staging = Batch::new();
        let Ok(num_a) = staging.stage(&Number { value: 7 }) else {
            panic!("number stages");
        };
        let Ok(num_b) = staging.stage(&Number { value: 9 }) else {
            panic!("second number stages");
        };
        let Ok(dbl) = staging.stage(&Doubled { value: 42 }) else {
            panic!("doubled stages");
        };
        let Ok(missing_num) = staging.stage(&Number { value: 99 }) else {
            panic!("missing number stages");
        };

        let mut batch = ReadBatch::new();
        assert!(batch.is_empty());
        let dbl_slot = batch.add(dbl);
        let nums_slice = batch.add_all(&[num_a, missing_num, num_b]);
        assert_eq!(batch.len(), 4);
        assert_eq!(batch.into_refs(), [dbl.erase(), num_a.erase(), missing_num.erase(), num_b.erase()]);

        let mut fetched = FetchedBatch::from_answered(
            4,
            Some(vec![
                Some(encode_journaled(&Doubled { value: 42 })),
                Some(encode_journaled(&Number { value: 7 })),
                None,
                Some(vec![1, 2]), // truncated u32
            ]),
        );
        assert_eq!(fetched.take(dbl_slot), Ok(Doubled { value: 42 }));
        let nums = fetched.take_all(nums_slice);
        assert_eq!(nums.len(), 3);
        assert_eq!(nums[0], Ok(Number { value: 7 }));
        assert_eq!(nums[1], Err(ReadError::Missing(missing_num.erase())));
        assert!(
            matches!(nums[2], Err(ReadError::Decode { reference, error: DecodeError::UnexpectedEnd }) if reference == num_b.erase())
        );
    }

    #[test]
    fn wrong_count_or_unanswered_returns_unanswered_for_every_slot() {
        let mut staging = Batch::new();
        let Ok(num) = staging.stage(&Number { value: 1 }) else {
            panic!("number stages");
        };
        let mut batch = ReadBatch::new();
        let slot = batch.add(num);
        let _ = batch.into_refs();

        let mut fetched = FetchedBatch::from_answered(1, Some(Vec::new()));
        assert_eq!(fetched.take(slot), Err(ReadError::Unanswered));
    }

    #[test]
    fn slot_from_another_batch_out_of_range_or_already_taken_returns_unanswered() {
        let mut staging = Batch::new();
        let Ok(num) = staging.stage(&Number { value: 5 }) else {
            panic!("number stages");
        };
        let mut batch_a = ReadBatch::new();
        let slot_a = batch_a.add(num);
        let mut batch_b = ReadBatch::new();
        let slot_b0 = batch_b.add(num);
        let slot_b1 = batch_b.add(num);
        let _ = (batch_a.into_refs(), batch_b.into_refs());

        let mut fetched = FetchedBatch::from_answered(1, Some(vec![Some(encode_journaled(&Number { value: 5 }))]));
        assert_eq!(fetched.take(slot_a), Ok(Number { value: 5 }));
        assert_eq!(fetched.take(slot_b0), Err(ReadError::Unanswered));
        assert_eq!(fetched.take(slot_b1), Err(ReadError::Unanswered));
    }
}
