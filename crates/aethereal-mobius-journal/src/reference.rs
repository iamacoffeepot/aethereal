//! References to stored artifacts: typed by their kind, and erased (ADR-0063).

use crate::boundary::Cite;
use aethereal_data::{
    Boundary, Budget, Decode, DecodeError, Digest, Element, Encode, EncodeError, Field, Key, Kind, KindId, KindKey,
    Plain, Reader, Schema, Shape, Writer, from_bytes,
};
use core::cmp::Ordering;
use core::fmt;
use core::hash::{Hash, Hasher};
use core::marker::PhantomData;

/// The bytes an erased reference is written as: its key, id, and digest.
const ERASED_BYTES: usize = 48;

/// What an erased reference is written as: its key, id, and digest, in that order.
const ERASED_FIELDS: Shape = Shape::Struct {
    name: "ErasedRef",
    fields: &[
        Field { name: "kind_key", shape: KindKey::SHAPE },
        Field { name: "kind_id", shape: KindId::SHAPE },
        Field { name: "digest", shape: Digest::SHAPE },
    ],
};

/// A reference to a stored artifact of the kind `K`: the digest of its framed bytes (ADR-0063).
///
/// It is written as its 32-byte [`Digest`], and, encoded at the [`Journaled`](crate::Journaled) boundary, cites the
/// artifact it names with `K`'s key and id. It compares, orders, and hashes as its digest, whatever `K` is.
pub struct Ref<K> {
    digest: Digest,
    kind: PhantomData<fn() -> K>,
}

impl<K> Ref<K> {
    /// The reference to the artifact of kind `K` whose framed bytes have the digest `digest`: made only where the
    /// digest was computed from such bytes, or checked against the kind they were written as.
    pub(crate) const fn from_digest(digest: Digest) -> Self {
        Self { digest, kind: PhantomData }
    }

    /// The digest of the artifact's framed bytes.
    #[must_use]
    pub const fn digest(&self) -> Digest {
        self.digest
    }
}

impl<K: Kind> Ref<K> {
    /// The reference with its kind written beside it, rather than in its type.
    #[must_use]
    pub const fn erase(self) -> ErasedRef {
        ErasedRef { kind_key: K::KEY, kind_id: KindId::of::<K>(), digest: self.digest }
    }
}

impl<K> Clone for Ref<K> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<K> Copy for Ref<K> {}

impl<K> fmt::Debug for Ref<K> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Ref").field(&self.digest).finish()
    }
}

impl<K> PartialEq for Ref<K> {
    fn eq(&self, other: &Self) -> bool {
        self.digest == other.digest
    }
}

impl<K> Eq for Ref<K> {}

impl<K> PartialOrd for Ref<K> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl<K> Ord for Ref<K> {
    fn cmp(&self, other: &Self) -> Ordering {
        self.digest.cmp(&other.digest)
    }
}

impl<K> Hash for Ref<K> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.digest.hash(state);
    }
}

/// A link to a `K`, written as its digest: a kind that holds one is laid out with `K`'s key, so holding a reference to
/// another kind is another layout, and a kind may hold references to itself, as its key does not follow its shape.
impl<K: Kind> Schema for Ref<K> {
    const SHAPE: Shape = Shape::Link { written: &Digest::SHAPE, kind: Some(K::KEY) };
}

/// Cites the artifact, then writes its digest.
impl<B: Boundary, K: Kind> Encode<B> for Ref<K>
where
    for<'a> B::WriterOffers<'a>: Cite,
{
    fn encode(&self, out: &mut Writer<'_, B>) -> Result<(), EncodeError> {
        out.offers().cite(self.erase());
        self.digest.encode(out)
    }
}

/// Reads the digest. A reference read back names what it named when written: that the artifact is there, and is a
/// `K`, is the journal's to check where the reference was appended.
impl<B: Boundary, K> Decode<B> for Ref<K> {
    fn decode(input: &mut Reader<'_, B>) -> Result<Self, DecodeError> {
        Ok(Self::from_digest(Digest::decode(input)?))
    }
}

impl<K: Kind> Plain for Ref<K> {}

impl<B: Boundary, K> Element<B> for Ref<K> {}

/// A set of references, or a map keyed by them, is written in the order of their digests.
impl<K: Kind> Key for Ref<K> {}

/// A reference to a stored artifact with its kind written beside it: its key, its id, and the digest of its framed
/// bytes (ADR-0063). 48 bytes on the wire.
///
/// The key groups artifacts and heads by the kind's name across changes to its layout, and the id checks the exact
/// layout. It is made by [`Ref::erase`], by a [`Batch`](crate::Batch) staging bytes it checked against their kind's
/// schema, by [`ErasedRef::from_parts`] from a kind and a digest a reader holds apart, or read back from bytes one was
/// written to. However it was made, the journal holds it to what it names wherever it is cited (ADR-0063).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ErasedRef {
    kind_key: KindKey,
    kind_id: KindId,
    digest: Digest,
}

impl ErasedRef {
    /// The reference to the artifact of the kind keyed `kind_key` and of id `kind_id` whose framed bytes have the
    /// digest `digest`, its kind written beside a digest held apart from it: as the digest a `Ref<K>` field was read
    /// back as, paired with the kind a reader without `K`'s Rust type knows it to be, such as the kind a session slot
    /// declares (ADR-0069).
    ///
    /// Nothing here checks that such an artifact exists, or is of that kind: a reference names what it names, as one
    /// read back from bytes does. The journal checks it wherever it is cited: [`Batch::stage_erased`](crate::Batch)
    /// holds an artifact's citations to the references its bytes hold, and an append refuses a citation of an
    /// artifact that is not kept, or is kept as another kind (ADR-0063). [`ErasedRef::typed`] checks the key and id
    /// before a reader takes it as a `Ref<K>`.
    #[must_use]
    pub const fn from_parts(kind_key: KindKey, kind_id: KindId, digest: Digest) -> Self {
        Self { kind_key, kind_id, digest }
    }

    /// The key of the artifact's kind: its name's, for a named kind.
    #[must_use]
    pub const fn kind_key(&self) -> KindKey {
        self.kind_key
    }

    /// The id of the artifact's kind: its name and layout.
    #[must_use]
    pub const fn kind_id(&self) -> KindId {
        self.kind_id
    }

    /// The digest of the artifact's framed bytes.
    #[must_use]
    pub const fn digest(&self) -> Digest {
        self.digest
    }

    /// Whether it is the reference a link holds: the link to the kind keyed `kind` written as the digest `written`, or
    /// for a link that names no kind, the erased reference `written` holds (ADR-0063). A link to a kind written as
    /// other than a digest, or one naming no kind written as other than an erased reference, is no reference.
    pub(crate) fn is_linked_as(&self, kind: Option<KindKey>, written: &[u8]) -> bool {
        let Some(key) = kind else {
            return from_bytes::<Self>(written, &mut Budget::new(ERASED_BYTES)) == Ok(*self);
        };
        let Ok(digest) = <[u8; 32]>::try_from(written) else {
            return false;
        };

        self.kind_key == key && self.digest == Digest::from_bytes(digest)
    }

    /// The reference typed as a `K`: none when the artifact is not one, in `K`'s layout.
    #[must_use]
    pub fn typed<K: Kind>(self) -> Option<Ref<K>> {
        let is_k = self.kind_key == K::KEY && self.kind_id == KindId::of::<K>();

        is_k.then(|| Ref::from_digest(self.digest))
    }
}

/// A link that names its kind itself, written as its key, id, and digest.
impl Schema for ErasedRef {
    const SHAPE: Shape = Shape::Link { written: &ERASED_FIELDS, kind: None };
}

/// Cites the artifact, then writes its key, id, and digest.
impl<B: Boundary> Encode<B> for ErasedRef
where
    for<'a> B::WriterOffers<'a>: Cite,
{
    fn encode(&self, out: &mut Writer<'_, B>) -> Result<(), EncodeError> {
        out.offers().cite(*self);
        self.kind_key.encode(out)?;
        self.kind_id.encode(out)?;
        self.digest.encode(out)
    }
}

impl<B: Boundary> Decode<B> for ErasedRef {
    fn decode(input: &mut Reader<'_, B>) -> Result<Self, DecodeError> {
        let kind_key = KindKey::decode(input)?;
        let kind_id = KindId::decode(input)?;
        let digest = Digest::decode(input)?;
        Ok(Self { kind_key, kind_id, digest })
    }
}

impl Plain for ErasedRef {}

impl<B: Boundary> Element<B> for ErasedRef {}

/// A set of erased references, or a map keyed by them, is written in the order of their key, id, and digest.
impl Key for ErasedRef {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::samples::Count;
    use aethereal_data::{Budget, from_bytes, to_bytes};
    use alloc::vec::Vec;

    #[test]
    fn a_reference_is_written_as_its_digest() {
        // Catches a typed reference that writes its kind beside its digest, past the 32 bytes the ADR states.
        // Tripwire: a `Ref<K>` field's layout in every kind that holds one (ADR-0063).
        let digest = Digest::of(b"count");
        assert_eq!(to_bytes(&Ref::<Count>::from_digest(digest)), Ok(digest.bytes().to_vec()));
    }

    #[test]
    fn an_erased_reference_is_its_key_id_and_digest() {
        // Catches fields written in another order, or a width other than the 48 bytes the ADR states.
        // Tripwire: an `ErasedRef` field's layout, in `HeadMoved` and every entry's citations (ADR-0063).
        let digest = Digest::of(b"count");
        let erased = Ref::<Count>::from_digest(digest).erase();
        let mut expected = Vec::new();
        expected.extend_from_slice(&Count::KEY.plain_bytes());
        expected.extend_from_slice(&KindId::of::<Count>().plain_bytes());
        expected.extend_from_slice(&digest.bytes());
        assert_eq!(expected.len(), 48);
        assert_eq!(to_bytes(&erased), Ok(expected));
    }

    #[test]
    fn an_erased_reference_reads_back() {
        // Catches a decoder that reads its fields in another order than the encoder writes them.
        let erased = Ref::<Count>::from_digest(Digest::of(b"count")).erase();
        let bytes = to_bytes(&erased).unwrap_or_default();
        assert_eq!(from_bytes::<ErasedRef>(&bytes, &mut Budget::new(64)), Ok(erased));
    }

    #[test]
    fn typing_an_erased_reference_checks_its_kind() {
        // Catches a typed view of an artifact of another kind, or of the same name in another layout, which a caller
        // would decode as the wrong type.
        use crate::samples::{CountWide, Tally};
        let erased = Ref::<Count>::from_digest(Digest::of(b"count")).erase();
        assert_eq!(erased.typed::<Count>(), Some(Ref::from_digest(Digest::of(b"count"))));
        assert_eq!(erased.typed::<Tally>(), None);
        assert_eq!(erased.typed::<CountWide>(), None);
    }
}
