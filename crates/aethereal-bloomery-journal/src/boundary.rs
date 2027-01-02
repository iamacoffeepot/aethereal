//! `Journaled`: the boundary that collects what a value cites as it is encoded (ADR-0063).

use crate::{BYTES_PER_WRITTEN, ErasedRef};
use aethereal_data::{Boundary, Budget, Decode, DecodeError, Element, Reader};
use alloc::vec::Vec;

/// The boundary an event or artifact is written across into the journal (ADR-0063).
///
/// Its writer holds the [`Citations`] of the value being written: every [`Ref`](crate::Ref) and
/// [`ErasedRef`] the value holds, at any depth, cites itself there as it is written. Reading at it offers nothing.
///
/// A `String`, alone or in a collection, does not cross it, as it does not cross `Actors`: an event or an artifact is
/// immutable once written, so its text is a [`Str`](aethereal_data::Str), a `BoundedStr`, or a `FixedStr` (ADR-0062).
///
/// ```compile_fail,E0277
/// use aethereal_data::{Encode, Plain};
/// use aethereal_bloomery_journal::Journaled;
///
/// #[derive(Plain)]
/// #[kind(name = "aether.doc.note")]
/// struct Note {
///     text: String,
/// }
///
/// fn journal<K: Encode<Journaled>>() {}
///
/// journal::<Note>();
/// ```
///
/// ```compile_fail,E0277
/// use aethereal_data::{Decode, Plain};
/// use aethereal_bloomery_journal::Journaled;
///
/// #[derive(Plain)]
/// #[kind(name = "aether.doc.notes")]
/// struct Notes {
///     lines: Vec<String>,
/// }
///
/// fn journal<K: Decode<Journaled>>() {}
///
/// journal::<Notes>();
/// ```
///
/// ```compile_fail,E0277
/// use aethereal_data::{Encode, Plain};
/// use aethereal_bloomery_journal::Journaled;
///
/// #[derive(Plain)]
/// #[kind(name = "aether.doc.owner")]
/// struct Owner {
///     name: Option<String>,
/// }
///
/// fn journal<K: Encode<Journaled>>() {}
///
/// journal::<Owner>();
/// ```
///
/// A [`Rope`](aethereal_data::Rope) is likewise for mutable/growing actor state and never crosses `Journaled`
/// (ADR-0062):
///
/// ```compile_fail,E0277
/// use aethereal_data::{Encode, Plain, Rope};
/// use aethereal_bloomery_journal::Journaled;
///
/// #[derive(Plain)]
/// #[kind(name = "aether.doc.stream_entry")]
/// struct StreamEntry {
///     body: Rope,
/// }
///
/// fn journal<K: Encode<Journaled>>() {}
///
/// journal::<StreamEntry>();
/// ```
///
/// The same text as a [`Str`](aethereal_data::Str) crosses:
///
/// ```
/// use aethereal_data::{Decode, Encode, Plain, Str};
/// use aethereal_bloomery_journal::Journaled;
///
/// #[derive(Plain)]
/// #[kind(name = "aether.doc.note")]
/// struct Note {
///     text: Str,
///     lines: Vec<Str>,
///     owner: Option<Str>,
/// }
///
/// fn journal<K: Encode<Journaled> + Decode<Journaled>>() {}
///
/// journal::<Note>();
/// ```
pub struct Journaled;

impl Boundary for Journaled {
    type WriterOffers<'a> = Citations<'a>;
    type ReaderOffers<'a> = ();
}

/// A byte vector crosses [`Journaled`]: a [`Blob`](crate::Blob) is the artifact of raw bytes, and its bytes are the
/// journal's own to keep, not a blob of the engine's.
impl Element<Journaled> for u8 {}

/// What a writer offers a reference to an artifact being written: somewhere to report it (ADR-0063).
///
/// A boundary whose writer offers it carries references to artifacts. The journal's records each; the others a
/// reference crosses, `Bare` and the actor boundaries, keep none, and the reference is its bytes alone there.
pub trait Cite {
    /// Reports that the value being written refers to `reference`.
    fn cite(&mut self, reference: ErasedRef);
}

/// Where a writer at [`Journaled`] records each reference written, in the order they are written.
pub struct Citations<'a> {
    cited: &'a mut Vec<ErasedRef>,
}

impl<'a> Citations<'a> {
    /// Citations that are appended to `cited`.
    #[must_use]
    pub const fn new(cited: &'a mut Vec<ErasedRef>) -> Self {
        Self { cited }
    }
}

impl Cite for Citations<'_> {
    fn cite(&mut self, reference: ErasedRef) {
        self.cited.push(reference);
    }
}

/// `Bare`'s writer: plain data keeps no citations, so a reference is plain data.
impl Cite for () {
    fn cite(&mut self, _: ErasedRef) {}
}

/// The `K` that the plain bytes `payload` hold, read at [`Journaled`] as they were written, within the budget a value
/// read back from its bytes is allowed.
pub fn decode<K: Decode<Journaled>>(payload: &[u8]) -> Result<K, DecodeError> {
    let mut budget = Budget::new(payload.len().saturating_mul(BYTES_PER_WRITTEN));
    let mut reader = Reader::<Journaled>::new(payload, &mut budget, ());
    let value = K::decode(&mut reader)?;
    let trailing = reader.input().len();
    if trailing != 0 {
        return Err(DecodeError::TrailingBytes { count: trailing });
    }

    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::samples::{Count, Nested, Tally, reference};
    use crate::{HeadMoved, Symbol};
    use aethereal_data::{Encode, EncodeError, Kind, Writer, to_bytes};
    use alloc::collections::BTreeMap;
    use alloc::vec;

    /// What `value` cites, written at [`Journaled`], with its bytes.
    fn journaled<T: Encode<Journaled>>(value: &T) -> Result<(Vec<u8>, Vec<ErasedRef>), EncodeError> {
        let mut cited = Vec::new();
        let mut out = Writer::<Journaled>::new(Citations::new(&mut cited));
        value.encode(&mut out)?;
        Ok((out.into_bytes(), cited))
    }

    /// A value holding references at every depth the walk must reach.
    fn nested() -> Nested {
        Nested {
            counts: vec![Some(reference::<Count>(b"first")), None, Some(reference::<Count>(b"second"))],
            tallies: BTreeMap::from([(1, reference::<Tally>(b"one")), (2, reference::<Tally>(b"two"))]),
            moved: HeadMoved { symbol: Symbol::new("main"), to: reference::<Count>(b"moved").erase() },
        }
    }

    #[test]
    fn every_nested_reference_is_cited_in_order() {
        // Catches a reference inside an option, a sequence, a map's values, or an erased one inside an event that is
        // written without citing, and citations recorded out of the order they are written in.
        let Ok((_, cited)) = journaled(&nested()) else {
            panic!("a nested value is written at the journal boundary");
        };
        assert_eq!(
            cited,
            [
                reference::<Count>(b"first").erase(),
                reference::<Count>(b"second").erase(),
                reference::<Tally>(b"one").erase(),
                reference::<Tally>(b"two").erase(),
                reference::<Count>(b"moved").erase(),
            ]
        );
    }

    #[test]
    fn a_cited_reference_keeps_its_kind() {
        // Catches a typed reference that cites with another kind's key or id than its own.
        let Ok((_, cited)) = journaled(&reference::<Tally>(b"one")) else {
            panic!("a reference is written at the journal boundary");
        };
        assert_eq!(cited.iter().map(ErasedRef::kind_key).collect::<Vec<_>>(), [Tally::KEY]);
    }

    #[test]
    fn citing_does_not_change_the_bytes() {
        // Catches a journal boundary that writes a reference's citation into its bytes, so the same value has two
        // layouts.
        let value = nested();
        let Ok((bytes, _)) = journaled(&value) else {
            panic!("a nested value is written at the journal boundary");
        };
        assert_eq!(to_bytes(&value), Ok(bytes));
    }
}
