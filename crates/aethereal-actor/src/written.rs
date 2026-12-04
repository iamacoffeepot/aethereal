//! Bytes written at [`Within`], with a pin on each blob they refer to and each held debt they carry (ADR-0014,
//! ADR-0017).

#[cfg(feature = "std")]
use crate::Bytes;
use crate::boundary::Tickets;
use crate::decoded::Refs;
use crate::held::Debt;
use crate::{Within, WithinReader, WithinWriter};
use aethereal_data::{Budget, Decode, DecodeError, Encode, EncodeError, Reader, Writer};
use alloc::vec::Vec;
#[cfg(feature = "guest")]
use core::mem;

/// How a [`Written`] buffer accounts for any [`Held`](crate::Held) debts encoded inside its bytes.
#[derive(Debug, Clone)]
enum Debts {
    /// Owned by this buffer: each encoded `Held` added one to its debt's holder count, cloned with `Written`,
    /// incremented on decode, and decremented when `Written` drops.
    #[allow(dead_code, reason = "held for Drop and Clone RAII accounting of encoded Held debts")]
    Tracked(Vec<Debt>),
    /// Carried across a guest boundary: the count lives in the carried bytes, so one decode takes it over without
    /// incrementing and dropping `Written` does not decrement.
    Carried,
}

/// A value written at [`Within`], a pin on the blob of each reference in it, and each held debt it carries, which keep
/// the blobs and debts for as long as the bytes are kept (ADR-0014, ADR-0017).
///
/// It is the only way to write or read at `Within`: a writer there keeps a pin on the blob of each reference it
/// writes and a holder count on each held debt it writes, and a reader takes each reference it reads as a copy of the
/// pin the bytes keep on its blob (refusing one whose blob they keep none on) and claims a fresh holder count for each
/// held debt read from tracked bytes. So a reference read back always names a kept blob, and dropping or cloning
/// `Written` never leaks or double-decrements a debt.
#[derive(Debug, Clone)]
pub struct Written {
    bytes: Vec<u8>,
    #[cfg(feature = "std")]
    pins: Vec<Bytes>,
    debts: Debts,
}

impl Default for Written {
    fn default() -> Self {
        Self {
            bytes: Vec::new(),
            #[cfg(feature = "std")]
            pins: Vec::new(),
            debts: Debts::Tracked(Vec::new()),
        }
    }
}

impl PartialEq for Written {
    fn eq(&self, other: &Self) -> bool {
        #[cfg(feature = "std")]
        {
            self.bytes == other.bytes && self.pins == other.pins
        }
        #[cfg(not(feature = "std"))]
        {
            self.bytes == other.bytes
        }
    }
}

impl Eq for Written {}

impl Written {
    /// `value`, written at [`Within`].
    ///
    /// # Errors
    ///
    /// Why `value` does not encode.
    pub fn of<T: Encode<Within> + ?Sized>(value: &T) -> Result<Self, EncodeError> {
        Self::writing(|out| value.encode(out))
    }

    /// What `write` writes at [`Within`]: for a value written in parts.
    ///
    /// # Errors
    ///
    /// What `write` fails with. Any debts recorded before the error are released as the buffer is discarded.
    pub(crate) fn writing(
        write: impl FnOnce(&mut Writer<'_, Within>) -> Result<(), EncodeError>,
    ) -> Result<Self, EncodeError> {
        #[cfg(feature = "std")]
        let mut pins = Vec::new();
        let mut debts = Vec::new();
        #[cfg(feature = "std")]
        let mut out = Writer::<Within>::new(WithinWriter::holding(&mut pins, &mut debts));
        #[cfg(not(feature = "std"))]
        let mut out = Writer::<Within>::new(WithinWriter::holding(&mut debts));
        write(&mut out)?;
        let bytes = out.into_bytes();

        Ok(Self {
            bytes,
            #[cfg(feature = "std")]
            pins,
            debts: Debts::Tracked(debts),
        })
    }

    /// `bytes` that keep `pins`: what another part or a guest's host hands over as written. A reference in them read
    /// back is a copy of one of `pins`, so a pin they lack is a reference refused, never a blob let go of too soon.
    #[cfg(feature = "std")]
    #[must_use]
    pub const fn new(bytes: Vec<u8>, pins: Vec<Bytes>) -> Self {
        Self { bytes, pins, debts: Debts::Carried }
    }

    /// `bytes`, which refer to no blob.
    #[cfg(not(feature = "std"))]
    #[must_use]
    pub const fn new(bytes: Vec<u8>) -> Self {
        Self { bytes, debts: Debts::Carried }
    }

    /// Transfers ownership of any tracked debts into raw carried guest bytes so dropping this `Written` does not
    /// decrement them after they have been handed to the host.
    #[cfg(feature = "guest")]
    pub(crate) fn transfer_debts(&mut self) {
        if let Debts::Tracked(debts) = mem::replace(&mut self.debts, Debts::Carried) {
            for debt in debts {
                debt.transfer();
            }
        }
    }

    /// Whether decoding a [`Held`](crate::Held) from this buffer claims a fresh holder count.
    const fn tracks_debts(&self) -> bool {
        matches!(self.debts, Debts::Tracked(_))
    }

    /// The value read back as `T`, allocating at most `limit` bytes, all of the bytes read. It is read where no actor
    /// reads it, so a protocol reference in it is refused: an actor's own state and contexts are read where the actor
    /// proves each one (ADR-0054).
    ///
    /// # Errors
    ///
    /// Why they do not read back as `T`: [`DecodeError::Unheld`] when a reference in them names a blob they keep no pin
    /// on, [`DecodeError::Refused`] when they hold a protocol reference, and [`DecodeError::TrailingBytes`] when bytes
    /// are left over.
    pub fn read<T: Decode<Within>>(&self, limit: usize) -> Result<T, DecodeError> {
        self.read_with(limit, Refs::Refused)
    }

    /// Reads carried state with a custom [`Reader<Within>`] callback, preserving blob pins, carried protocol
    /// references, and held-debt accounting (ADR-0054, ADR-0066).
    ///
    /// # Errors
    ///
    /// What `read` fails with, or [`DecodeError::TrailingBytes`] when unread bytes remain.
    pub fn read_carried<T>(
        &self,
        limit: usize,
        read: impl FnOnce(&mut Reader<'_, Within>) -> Result<T, DecodeError>,
    ) -> Result<T, DecodeError> {
        self.reading(limit, Refs::Carried, |reader| {
            let value = read(reader)?;
            let count = reader.input().len();
            if count == 0 {
                Ok(value)
            } else {
                Err(DecodeError::TrailingBytes { count })
            }
        })
    }

    /// The value read back as `T`, as [`Self::read`] reads it, each protocol reference in it done with as `refs` says
    /// (ADR-0054).
    ///
    /// # Errors
    ///
    /// What [`Self::read`] fails with, and what `refs` refuses.
    pub(crate) fn read_with<T: Decode<Within>>(&self, limit: usize, refs: Refs<'_>) -> Result<T, DecodeError> {
        self.reading(limit, refs, whole)
    }

    /// Peeks `T` from these bytes without consuming any carried debt ownership: always claims a fresh holder count for
    /// each decoded [`Held`](crate::Held) so dropping the temporary decoded value nets zero.
    ///
    /// # Errors
    ///
    /// What [`Self::read_with`] fails with.
    pub(crate) fn peek_tickets<T: Decode<Within>>(
        &self,
        limit: usize,
        reading: (Refs<'_>, Tickets<'_>),
    ) -> Result<T, DecodeError> {
        self.reading_with(limit, reading, true, whole)
    }

    /// What `read` reads of the bytes, allocating at most `limit` bytes: for a value read in parts.
    ///
    /// # Errors
    ///
    /// What `read` fails with.
    pub(crate) fn reading<T>(
        &self,
        limit: usize,
        refs: Refs<'_>,
        read: impl FnOnce(&mut Reader<'_, Within>) -> Result<T, DecodeError>,
    ) -> Result<T, DecodeError> {
        self.reading_tickets(limit, (refs, Tickets::Unnoted), read)
    }

    /// What `read` reads of the bytes, as [`Self::reading`] reads it, the ticket of each handle in them done with as
    /// `tickets` says: what a moved guest's new code reads of what it holds (ADR-0010, ADR-0054).
    ///
    /// # Errors
    ///
    /// What `read` fails with.
    pub(crate) fn reading_tickets<T>(
        &self,
        limit: usize,
        reading: (Refs<'_>, Tickets<'_>),
        read: impl FnOnce(&mut Reader<'_, Within>) -> Result<T, DecodeError>,
    ) -> Result<T, DecodeError> {
        self.reading_with(limit, reading, self.tracks_debts(), read)
    }

    /// Reads these bytes using `recounts_debts` to decide whether decoding a [`Held`](crate::Held) claims a fresh
    /// holder count.
    fn reading_with<T>(
        &self,
        limit: usize,
        (refs, tickets): (Refs<'_>, Tickets<'_>),
        recounts_debts: bool,
        read: impl FnOnce(&mut Reader<'_, Within>) -> Result<T, DecodeError>,
    ) -> Result<T, DecodeError> {
        let mut budget = Budget::new(limit);
        #[cfg(feature = "std")]
        let offers = WithinReader::of(&self.pins, refs).with_tickets(tickets).recounting_debts(recounts_debts);
        #[cfg(not(feature = "std"))]
        let offers = WithinReader::of(refs).with_tickets(tickets).recounting_debts(recounts_debts);
        let mut reader = Reader::<Within>::new(&self.bytes, &mut budget, offers);

        read(&mut reader)
    }

    /// `part`, a piece of these bytes, read back as `T`, allocating out of `budget`, all of the piece read: for a value
    /// read a piece at a time, each piece's references copies of the pins these bytes keep (ADR-0054). A piece of other
    /// bytes reads only references to blobs these keep, so it is refused a reference, never handed one to a blob let go
    /// of.
    ///
    /// # Errors
    ///
    /// Why the piece does not read back as `T`, as [`Self::read`] says.
    pub(crate) fn read_part<T: Decode<Within>>(&self, part: &[u8], budget: &mut Budget) -> Result<T, DecodeError> {
        // A piece is read by a guest's new code as it takes over, which no turn runs, so no proof of it is held yet: the
        // move checks each reference of the new state (ADR-0054).
        #[cfg(feature = "std")]
        let offers = WithinReader::of(&self.pins, Refs::Carried).recounting_debts(self.tracks_debts());
        #[cfg(not(feature = "std"))]
        let offers = WithinReader::of(Refs::Carried).recounting_debts(self.tracks_debts());
        let mut reader = Reader::<Within>::new(part, budget, offers);

        whole(&mut reader)
    }

    /// The bytes.
    #[must_use]
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// The pins the bytes keep: one on the blob of each reference in them.
    #[cfg(feature = "std")]
    #[must_use]
    pub fn pins(&self) -> &[Bytes] {
        &self.pins
    }
}

/// The value `reader` holds read as `T`, all of its bytes read.
///
/// # Errors
///
/// Why they do not read as `T`, and [`DecodeError::TrailingBytes`] when bytes are left over.
fn whole<T: Decode<Within>>(reader: &mut Reader<'_, Within>) -> Result<T, DecodeError> {
    let value = T::decode(reader)?;
    let count = reader.input().len();
    let is_whole = count == 0;
    if !is_whole {
        return Err(DecodeError::TrailingBytes { count });
    }

    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Due, Held, Owed, SeatNumber, Seated, holders};
    use aethereal_data::{ActorId, Schema, Shape};
    use aethereal_data::{Decode, Encode};
    use alloc::string::String;

    fn net_change(changes: &[(Owed, i64)], owed: Owed) -> i64 {
        changes.iter().filter(|(seen, _)| *seen == owed).map(|(_, by)| *by).sum()
    }

    struct HalfEncoded<'a>(&'a Held<u32>);

    impl Schema for HalfEncoded<'_> {
        const SHAPE: Shape = Held::<u32>::SHAPE;
    }

    impl Encode<Within> for HalfEncoded<'_> {
        fn encode(&self, out: &mut Writer<'_, Within>) -> Result<(), EncodeError> {
            self.0.encode(out)?;
            Err(EncodeError::NotCarried { name: "after_held" })
        }
    }

    #[test]
    fn written_tracks_held_debts_across_drop_clone_reads_and_partial_encode_failure() {
        // Catches a Written holding a Held leaking its debt when dropped unread, under-counting when cloned or read
        // more than once, or leaking when encoding fails after a Held field.
        let owed = Owed {
            holder: Seated { id: ActorId::new(1), seat: SeatNumber::new(1) },
            asker: Seated { id: ActorId::new(2), seat: SeatNumber::new(2) },
            request: 7,
        };
        holders::open(Vec::new());
        {
            let held: Held<u32> = Held::new(owed, Due::Never);

            // 1. Written dropped unread: net change from Written is 0.
            let written = Written::of(&held).expect("Held encodes");
            drop(written);

            // 2. Written cloned and read twice: every copy and decoded Held balances to 0 when dropped.
            let first = Written::of(&held).expect("Held encodes");
            let second = first.clone();
            let copy_a: Held<u32> = first.read(64).expect("first read");
            let copy_b: Held<u32> = first.read(64).expect("second read");
            let copy_c: Held<u32> = second.read(64).expect("cloned read");
            drop(first);
            drop(second);
            drop((copy_a, copy_b, copy_c));

            // 3. Partial encode failure after a Held field: debt recorded before the error is released immediately.
            assert!(Written::of(&HalfEncoded(&held)).is_err());

            // Original held drops here (-1 from the initial Held::new, which didn't call +1).
        }
        let changes = holders::close();
        assert_eq!(net_change(&changes, owed), -1, "only the original Held's own drop should remain: {changes:?}");
    }

    #[test]
    fn read_carried_decodes_whole_buffer_and_rejects_trailing_bytes_or_budget_overflow() {
        // Catches `read_carried` ignoring trailing bytes, bypassing the read limit, or dropping values.
        let pair = (42u64, String::from("hello"));
        let written = Written::of(&pair).expect("pair encodes");

        let decoded = written
            .read_carried(64, |reader| {
                let first = u64::decode(reader)?;
                let second = String::decode(reader)?;
                Ok((first, second))
            })
            .expect("full decode succeeds");
        assert_eq!(decoded, pair);

        let trailing = written.read_carried(64, u64::decode);
        assert!(matches!(trailing, Err(DecodeError::TrailingBytes { count }) if count > 0));

        let over_budget = written.read_carried(2, |reader| {
            let _ = u64::decode(reader)?;
            String::decode(reader)
        });
        assert!(matches!(over_budget, Err(DecodeError::BudgetExceeded { .. })));
    }
}
