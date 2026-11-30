//! What an actor reads, proven as it reads it: each protocol reference in mail, an answer, a context, or a config is
//! checked against the table as a cast is, and a reference to a guest relies on it, held by the actor that read it
//! (ADR-0054).

use super::{Asked, Doing, Seat, Turning, has_ended};
use crate::decoded::{Decoded, Refs, unkept};
use crate::{Actors, Declared, Guard, HolderSet, Listing, Mail, Reliant, Seated, Table};
use aethereal_data::{ActorId, Decode, DecodeError, Kind, KindId};
use alloc::vec::Vec;

impl Asked {
    /// Proves each protocol reference `noted` holds, which the actor `me` read, as a cast proves one, reading each
    /// actor's type from the children this turn stood up or from `table`: a reference to an actor that has ended is
    /// taken as it is, as every reference to an ended actor is (ADR-0008); one to a live actor whose type does not keep
    /// every kind of its protocol, with the answer the protocol carries for it, refuses the read; and one to a guest
    /// relies on it for its protocol, held by `me` in `held`, asked here as a cast asks, unless `me` proved it of that
    /// type before (ADR-0016, ADR-0054). Every reference is checked before any is relied on, so a read refused relies
    /// on nothing.
    ///
    /// # Errors
    ///
    /// [`DecodeError::Refused`] when a reference's actor's type does not keep its protocol.
    pub(crate) fn prove(
        &mut self,
        me: Seated,
        table: &dyn Table,
        held: &mut HolderSet,
        noted: &[Decoded],
    ) -> Result<(), DecodeError> {
        let stood = &self.stood_seats;
        let found = |id: ActorId| stood.get(&id.bits()).map(|(_, declared)| *declared).or_else(|| table.declared(id));
        for decoded in noted {
            let kept = found(decoded.on.id).is_none_or(|declared| keeps(declared, decoded, held));
            if !kept {
                return Err(unkept());
            }
        }

        let ended = |id| has_ended(table, stood, id);
        let effects = &mut self.buffers.effects;
        for decoded in noted {
            let on = decoded.on.id;
            let Some(declared) = found(on) else {
                continue;
            };
            // A native actor's code never moves, and a proof this actor made before, of the same type, writes nothing.
            let relies = declared.moves() && !held.proven(on, decoded.proving, declared);
            if relies {
                let (proving, relying) = (decoded.proving, decoded.proving.relying().iter().copied());
                held.rely((me, on), (proving.id(), declared), relying, (&ended, effects));
            }
        }

        Ok(())
    }
}

/// Whether the type `declared` declares keeps every kind of the protocol `decoded` was read for, as a cast reads it:
/// of the program's own code, from its listing; of a guest's, one its reader proved the protocol of before, of that
/// type, keeps it, as a guest moves only onto code that keeps what it is relied on for (ADR-0016, ADR-0054).
fn keeps(declared: &'static Declared, decoded: &Decoded, held: &HolderSet) -> bool {
    match declared.listing(decoded.proving) {
        Listing::Fixed(kept) => kept,
        Listing::Moves => held.proven(decoded.on.id, decoded.proving, declared) || decoded.proving.kept_by(declared),
    }
}

impl Turning<'_> {
    /// What `read` reads, handed what it does with each protocol reference it reads, as [`read_proven`] does, held by
    /// this actor.
    ///
    /// # Errors
    ///
    /// What [`read_proven`] fails with.
    pub(crate) fn proven<T>(
        &mut self,
        read: impl FnOnce(Refs<'_>) -> Result<T, DecodeError>,
    ) -> Result<T, DecodeError> {
        read_proven((self.me, self.table), (self.keeps.reliant(), self.asked), read)
    }
}

impl Seat<'_> {
    /// What `read` reads, handed what it does with each protocol reference it reads, as [`read_proven`] does, held by
    /// this actor.
    ///
    /// # Errors
    ///
    /// What [`read_proven`] fails with.
    fn proven<T>(&mut self, read: impl FnOnce(Refs<'_>) -> Result<T, DecodeError>) -> Result<T, DecodeError> {
        read_proven((self.me, self.table), (self.held.reborrow(), self.asked), read)
    }
}

/// What `read` reads in a turn of the actor `me`, which reads `table`, handed what it does with each protocol reference
/// it reads: each noted, and proven once the value is read, as [`Asked::prove`] proves it, held by `me` in what it holds
/// of its proofs, `held`, and asked for in `asked`; or, in a guest's code, whose host holds its proofs, taken as its host
/// proved it (ADR-0054). Most values hold no reference, and cost one test more.
///
/// # Errors
///
/// What `read` fails with, and [`DecodeError::Refused`] when a reference's actor's type does not keep its protocol.
fn read_proven<T>(
    (me, table): (Seated, &dyn Table),
    (held, asked): (Reliant<'_>, &mut Asked),
    read: impl FnOnce(Refs<'_>) -> Result<T, DecodeError>,
) -> Result<T, DecodeError> {
    let Reliant::Here(held) = held else {
        return read(Refs::Hosted);
    };
    let mut noted = Vec::new();
    let value = read(Refs::Noted(&mut noted))?;
    if !noted.is_empty() {
        asked.prove(me, table, held, &noted)?;
    }

    Ok(value)
}

impl<Me, F: Guard<Me>> Doing<'_, Me, F> {
    /// The contents of `mail`, when it is of kind `K`, each protocol reference in them proven as this actor reads it,
    /// as a cast proves one, and held by this actor: what a fallback reads the mail it is handed with (ADR-0054).
    /// Nothing when it is of another kind.
    ///
    /// # Errors
    ///
    /// Why the bytes do not read as `K`, as mail that does not read is its sender's fault, and
    /// [`DecodeError::Refused`] when a reference's actor's type does not keep its protocol.
    pub fn read_mail<K: Kind + Decode<Actors>>(&mut self, mail: &Mail<'_>) -> Result<Option<K>, DecodeError> {
        let is_kind = mail.kind() == KindId::of::<K>();
        if !is_kind {
            return Ok(None);
        }

        self.seat.proven(|refs| mail.contents(refs)).map(Some)
    }
}
