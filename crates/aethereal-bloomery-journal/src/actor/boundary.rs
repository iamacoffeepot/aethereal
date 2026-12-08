//! The actor boundaries a reference crosses as its bytes alone: mail and an actor's state keep no citations
//! (ADR-0063).

use crate::{Cite, ErasedRef};
use aethereal_actor::{ActorsWriter, WithinWriter};

/// Mail keeps no citations: a reference crosses between actors as its bytes.
impl Cite for ActorsWriter<'_> {
    fn cite(&mut self, _: ErasedRef) {}
}

/// An actor's state keeps no citations: a reference is kept as its bytes.
impl Cite for WithinWriter<'_> {
    fn cite(&mut self, _: ErasedRef) {}
}

#[cfg(test)]
mod tests {
    use crate::samples::Nested;
    use crate::{HeadMoved, Journaled};
    use aethereal_actor::{Actors, Within};
    use aethereal_data::{Bare, Encode};

    #[test]
    fn a_value_holding_references_crosses_every_boundary() {
        // Catches a reference whose codec is bounded by a writer that only the journal's offers, so a kind that holds
        // one cannot be mail, an actor's state, or plain data.
        fn crosses<T: Encode<Bare> + Encode<Actors> + Encode<Within> + Encode<Journaled>>() {}

        crosses::<Nested>();
        crosses::<HeadMoved>();
    }
}
