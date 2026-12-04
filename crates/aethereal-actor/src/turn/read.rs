//! What an actor reads, proven as it reads it: each protocol reference in mail, an answer, a context, or a config is
//! checked against the table as a cast is, and a reference to a guest relies on it, held by the actor that read it
//! (ADR-0054).

use super::{Asked, Doing, Seat, Turning, has_ended};
use crate::decoded::{Decoded, Refs, unkept};
use crate::{Actors, Declared, Effect, Guard, HolderSet, Listing, Mail, Reliant, SeatNumber, Seated, Table};
use aethereal_data::{ActorId, Decode, DecodeError, Kind, KindId, Schema};
use alloc::collections::BTreeMap;
use alloc::vec::Vec;

/// The children a turn stood up, and what their types declare, under the bits of their ids.
type Stood = BTreeMap<u64, (SeatNumber, &'static Declared)>;

/// No children stood up.
static NONE_STOOD: Stood = BTreeMap::new();

/// The children a turn stood up, as a proof made for the turn reads them: before the table, which holds them only once
/// the step's stands are folded (ADR-0054). A host that begins a child of a guest's code for a turn hands it the
/// turn's, so a reference the child's `begin` reads to a sibling stood up before it is proven of the sibling's type, as
/// a native read proves it.
#[derive(Clone, Copy)]
pub struct StoodUp<'a> {
    seats: &'a Stood,
}

impl<'a> StoodUp<'a> {
    /// None: what a call no turn's children are known to is handed.
    pub const NONE: StoodUp<'static> = StoodUp { seats: &NONE_STOOD };

    /// The children `seats` holds.
    pub(super) const fn of(seats: &'a Stood) -> Self {
        Self { seats }
    }

    /// What the type of the child stood up under the id `id` declares, when there is one.
    #[must_use]
    pub fn declared(self, id: ActorId) -> Option<&'static Declared> {
        self.seats.get(&id.bits()).map(|(_, declared)| *declared)
    }
}

/// What the proof of one reference read finds of its actor (ADR-0054).
enum Found {
    /// Nothing more to do: the actor has ended, as a reference to an ended actor reads as one; or its type keeps the
    /// reference's protocol and the reader relies on nothing new, as the actor runs the program's own code, which
    /// never moves, or is a guest the reader proved the protocol of before, of the type it runs.
    Kept,
    /// A guest whose type keeps the protocol, which the reader has not proved it of before, of that type: the reader
    /// relies on it for the protocol from now on.
    Relies(&'static Declared),
    /// A live actor whose type does not keep every kind of the protocol, with the answer the protocol carries for it.
    Unkept,
}

impl Asked {
    /// Proves each protocol reference `noted` holds, which the actor `me` read, as [`prove`] does, reading `table`,
    /// holding what the proofs rely on in `held`, and asking for it among this turn's effects.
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
        prove(noted, (me, table), (&self.stood_seats, &mut self.buffers.effects), held)
    }
}

/// Proves each protocol reference `noted` holds, which the actor `me` read, as a cast proves one, reading each actor's
/// type from the children the turn stood up, `stood`, or from `table`: a reference to an actor that has ended is taken
/// as it is, as every reference to an ended actor is (ADR-0008); one to a live actor whose type does not keep every
/// kind of its protocol, with the answer the protocol carries for it, refuses the read; and one to a guest relies on it
/// for its protocol, held by `me` in `held` and asked for in `effects`, as a cast asks, unless `me` proved it of that
/// type before (ADR-0016, ADR-0054). Every reference is checked before any is relied on, so a read refused relies on
/// nothing.
///
/// # Errors
///
/// [`DecodeError::Refused`] when a reference's actor's type does not keep its protocol.
fn prove(
    noted: &[Decoded],
    (me, table): (Seated, &dyn Table),
    (stood, effects): (&Stood, &mut Vec<Effect>),
    held: &mut HolderSet,
) -> Result<(), DecodeError> {
    let declared = |id: ActorId| stood.get(&id.bits()).map(|(_, declared)| *declared).or_else(|| table.declared(id));
    let mut relies = false;
    for decoded in noted {
        match found(declared(decoded.on.id), decoded, held) {
            Found::Kept => {}
            Found::Relies(_) => relies = true,
            Found::Unkept => return Err(unkept()),
        }
    }
    // Most references are of native actors, or of guests their reader proved before.
    if !relies {
        return Ok(());
    }

    let ended = |id| has_ended(table, stood, id);
    for decoded in noted {
        if let Found::Relies(read) = found(declared(decoded.on.id), decoded, held) {
            let (proving, on) = (decoded.proving, decoded.on.id);
            held.rely((me, on), (proving.id(), read), proving.relying().iter().copied(), (&ended, effects));
        }
    }

    Ok(())
}

/// What the proof of the reference `decoded` finds of its actor, whose type, when it is live, `declared` declares, as
/// a cast reads it: of the program's own code, from its listing; of a guest's, one its reader, which holds `held`,
/// proved the protocol of before, of that type, keeps it, as a guest moves only onto code that keeps what it is relied
/// on for (ADR-0016, ADR-0054).
fn found(declared: Option<&'static Declared>, decoded: &Decoded, held: &HolderSet) -> Found {
    let Some(declared) = declared else {
        return Found::Kept;
    };
    let (on, proving) = (decoded.on.id, decoded.proving);

    match declared.listing(proving) {
        Listing::Fixed(true) => Found::Kept,
        Listing::Moves if held.proven(on, proving, declared) => Found::Kept,
        Listing::Moves if proving.kept_by(declared) => Found::Relies(declared),
        Listing::Fixed(false) | Listing::Moves => Found::Unkept,
    }
}

impl Turning<'_> {
    /// What `read` reads, a value of `T`, handed what it does with each protocol reference it reads, as
    /// [`read_proven`] does, held by this actor.
    ///
    /// # Errors
    ///
    /// What [`read_proven`] fails with.
    pub(crate) fn proven<T: Schema>(
        &mut self,
        read: impl FnOnce(Refs<'_>) -> Result<T, DecodeError>,
    ) -> Result<T, DecodeError> {
        read_proven((self.me, self.table), (self.keeps.reliant(), self.asked), read)
    }
}

impl Seat<'_> {
    /// What `read` reads, a value of `T`, handed what it does with each protocol reference it reads, as
    /// [`read_proven`] does, held by this actor.
    ///
    /// # Errors
    ///
    /// What [`read_proven`] fails with.
    fn proven<T: Schema>(&mut self, read: impl FnOnce(Refs<'_>) -> Result<T, DecodeError>) -> Result<T, DecodeError> {
        read_proven((self.me, self.table), (self.held.reborrow(), self.asked), read)
    }

    /// Runtime-typed counterpart to [`Self::proven`] for dynamic actors (ADR-0066): always proves any protocol
    /// reference decoded by `read` without requiring a compile-time `T: Schema`.
    ///
    /// # Errors
    ///
    /// What `read` fails with, and [`DecodeError::Refused`] when a reference's actor's type does not keep its
    /// protocol.
    pub(super) fn proven_dynamic<T>(
        &mut self,
        read: impl FnOnce(Refs<'_>) -> Result<T, DecodeError>,
    ) -> Result<T, DecodeError> {
        read_proven_any((self.me, self.table), (self.held.reborrow(), self.asked), read)
    }
}

/// What `read` reads, a value of `T`, in a turn of the actor `me`, which reads `table`, handed what it does with each
/// protocol reference it reads: each noted in `asked`, and proven once the value is read, as [`prove`] proves it, held
/// by `me` in what it holds of its proofs, `held`, and asked for among the turn's effects; or, in a guest's code, whose
/// host holds its proofs, each asked of its host as it is read, as the guest's cast asks, held by `me` (ADR-0054).
///
/// Whether `T` can hold a reference is read from its schema once for the type: a value of a type that holds none is
/// read as before, and a decoder that reads one anyway is refused.
///
/// # Errors
///
/// What `read` fails with, and [`DecodeError::Refused`] when a reference's actor's type does not keep its protocol.
fn read_proven<T: Schema>(
    (me, table): (Seated, &dyn Table),
    (held, asked): (Reliant<'_>, &mut Asked),
    read: impl FnOnce(Refs<'_>) -> Result<T, DecodeError>,
) -> Result<T, DecodeError> {
    let refers = const { T::SHAPE.holds_reference() };
    if !refers {
        return read(Refs::Refused);
    }
    read_proven_any((me, table), (held, asked), read)
}

/// Proves any protocol reference decoded by `read` without statically gating on `Schema::SHAPE` (ADR-0066).
fn read_proven_any<T>(
    (me, table): (Seated, &dyn Table),
    (held, asked): (Reliant<'_>, &mut Asked),
    read: impl FnOnce(Refs<'_>) -> Result<T, DecodeError>,
) -> Result<T, DecodeError> {
    let Reliant::Here(held) = held else {
        return read(Refs::Asked { by: me, table });
    };
    let Asked { noted, stood_seats, buffers, .. } = asked;
    noted.clear();
    let value = read(Refs::Noted(noted))?;
    prove(noted, (me, table), (stood_seats, &mut buffers.effects), held)?;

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
