//! Bytes written at [`Within`], with a pin on each blob they refer to (ADR-0014).

#[cfg(feature = "std")]
use crate::Bytes;
use crate::boundary::Tickets;
use crate::decoded::Refs;
use crate::{Within, WithinReader, WithinWriter};
use aethereal_data::{Budget, Decode, DecodeError, Encode, EncodeError, Reader, Writer};
use alloc::vec::Vec;

/// A value written at [`Within`], and a pin on the blob of each reference in it, which keep the blobs for as long as
/// the bytes are kept (ADR-0014).
///
/// It is the only way to write or read at `Within`: a writer there keeps a pin on the blob of each reference it
/// writes, and a reader takes each reference it reads as a copy of the pin the bytes keep on its blob, refusing one
/// whose blob they keep none on. So a reference read back always names a kept blob, and every pin goes when what holds
/// it does.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Written {
    bytes: Vec<u8>,
    #[cfg(feature = "std")]
    pins: Vec<Bytes>,
}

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
    /// What `write` fails with.
    pub(crate) fn writing(
        write: impl FnOnce(&mut Writer<'_, Within>) -> Result<(), EncodeError>,
    ) -> Result<Self, EncodeError> {
        #[cfg(feature = "std")]
        let mut pins = Vec::new();
        #[cfg(feature = "std")]
        let mut out = Writer::<Within>::new(WithinWriter::holding(&mut pins));
        #[cfg(not(feature = "std"))]
        let mut out = Writer::<Within>::new(WithinWriter::holding());
        write(&mut out)?;
        let bytes = out.into_bytes();

        Ok(Self {
            bytes,
            #[cfg(feature = "std")]
            pins,
        })
    }

    /// `bytes` that keep `pins`: what another part or a guest's host hands over as written. A reference in them read
    /// back is a copy of one of `pins`, so a pin they lack is a reference refused, never a blob let go of too soon.
    #[cfg(feature = "std")]
    #[must_use]
    pub const fn new(bytes: Vec<u8>, pins: Vec<Bytes>) -> Self {
        Self { bytes, pins }
    }

    /// `bytes`, which refer to no blob.
    #[cfg(not(feature = "std"))]
    #[must_use]
    pub const fn new(bytes: Vec<u8>) -> Self {
        Self { bytes }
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

    /// The value read back as `T`, as [`Self::read`] reads it, each protocol reference in it done with as `refs` says
    /// (ADR-0054).
    ///
    /// # Errors
    ///
    /// What [`Self::read`] fails with, and what `refs` refuses.
    pub(crate) fn read_with<T: Decode<Within>>(&self, limit: usize, refs: Refs<'_>) -> Result<T, DecodeError> {
        self.reading(limit, refs, whole)
    }

    /// The value read back as `T`, as [`Self::read_with`] reads it, the ticket of each handle in it done with as
    /// `tickets` says (ADR-0010, ADR-0054).
    ///
    /// # Errors
    ///
    /// What [`Self::read_with`] fails with.
    pub(crate) fn read_tickets<T: Decode<Within>>(
        &self,
        limit: usize,
        reading: (Refs<'_>, Tickets<'_>),
    ) -> Result<T, DecodeError> {
        self.reading_tickets(limit, reading, whole)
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
        (refs, tickets): (Refs<'_>, Tickets<'_>),
        read: impl FnOnce(&mut Reader<'_, Within>) -> Result<T, DecodeError>,
    ) -> Result<T, DecodeError> {
        let mut budget = Budget::new(limit);
        #[cfg(feature = "std")]
        let offers = WithinReader::of(&self.pins, refs).with_tickets(tickets);
        #[cfg(not(feature = "std"))]
        let offers = WithinReader::of(refs).with_tickets(tickets);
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
        let offers = WithinReader::of(&self.pins, Refs::Carried);
        #[cfg(not(feature = "std"))]
        let offers = WithinReader::of(Refs::Carried);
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
