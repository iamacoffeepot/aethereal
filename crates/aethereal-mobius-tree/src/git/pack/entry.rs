//! One entry of a pack: the object it holds, and the header that opens it with its type and inflated size (ADR-0068).

use super::PackFormatError;
use crate::git::{GitOid, ObjectKind};
use alloc::vec::Vec;

/// The type code of a commit.
const COMMIT_CODE: u8 = 1;
/// The type code of a tree.
const TREE_CODE: u8 = 2;
/// The type code of a blob.
const BLOB_CODE: u8 = 3;
/// The type code of an annotated tag.
const TAG_CODE: u8 = 4;
/// The type code of a delta against the entry a negative offset back.
const OFS_DELTA_CODE: u8 = 6;
/// The type code of a delta against the object an object name names.
const REF_DELTA_CODE: u8 = 7;
/// The bit of a header byte that says another follows.
const CONTINUES: u8 = 0x80;

/// One object a pack holds: its kind and its body, unframed (ADR-0068).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackObject {
    /// What the object is.
    pub kind: ObjectKind,
    /// Its bytes, as Git hashes them after the `"<kind> <length>\0"` header.
    pub body: Vec<u8>,
}

impl PackObject {
    /// The name Git gives the object.
    #[must_use]
    pub fn oid(&self) -> GitOid {
        GitOid::hash_object(self.kind, &self.body)
    }
}

/// What an entry's type code says it holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum EntryType {
    /// An object of its own, stored whole.
    Whole(ObjectKind),
    /// A delta against the entry a negative offset, which follows the header, back.
    OfsDelta,
    /// A delta against the object whose 20-byte name follows the header.
    RefDelta,
}

/// The type code Git writes for an object of `kind`.
const fn kind_code(kind: ObjectKind) -> u8 {
    match kind {
        ObjectKind::Commit => COMMIT_CODE,
        ObjectKind::Tree => TREE_CODE,
        ObjectKind::Blob => BLOB_CODE,
        ObjectKind::Tag => TAG_CODE,
    }
}

/// The header of an entry at `offset`, read from the start of `bytes`: its type, the size of its inflated data, and the
/// bytes the header takes.
///
/// The first byte holds the type in bits 4 to 6 and the low 4 bits of the size; each further byte, while the one before
/// has its top bit set, the next 7 bits.
pub(super) fn read_header(bytes: &[u8], offset: usize) -> Result<(EntryType, usize, usize), PackFormatError> {
    let first = *bytes.first().ok_or(PackFormatError::Truncated { offset })?;
    let type_code = (first >> 4) & 0x7;
    let entry_type = match type_code {
        COMMIT_CODE => EntryType::Whole(ObjectKind::Commit),
        TREE_CODE => EntryType::Whole(ObjectKind::Tree),
        BLOB_CODE => EntryType::Whole(ObjectKind::Blob),
        TAG_CODE => EntryType::Whole(ObjectKind::Tag),
        OFS_DELTA_CODE => EntryType::OfsDelta,
        REF_DELTA_CODE => EntryType::RefDelta,
        _ => return Err(PackFormatError::UnknownType { offset, type_code }),
    };

    let mut size = u64::from(first & 0x0F);
    let mut shift = 4;
    let mut read = 1;
    let mut byte = first;
    while byte & CONTINUES != 0 {
        byte = *bytes.get(read).ok_or(PackFormatError::Truncated { offset })?;
        read += 1;
        let bits = u64::from(byte & 0x7F);

        // A group shifted past 64 bits, or with bits that fall off the top, is a size no `u64` holds.
        let fits = shift < u64::BITS && (bits << shift) >> shift == bits;
        if !fits {
            return Err(PackFormatError::SizeOverflow { offset });
        }

        size |= bits << shift;
        shift += 7;
    }

    let size = usize::try_from(size).map_err(|_| PackFormatError::SizeOverflow { offset })?;
    Ok((entry_type, size, read))
}

/// Appends to `pack` the header of a whole object of `kind` whose body is `size_bytes` long.
pub(super) fn write_header(pack: &mut Vec<u8>, kind: ObjectKind, size_bytes: usize) {
    // A `usize` always fits a `u64` on the targets this builds for.
    let mut rest = u64::try_from(size_bytes).unwrap_or(u64::MAX);
    // The low 4 bits of a `u64` always fit a byte.
    let mut byte = kind_code(kind) << 4 | u8::try_from(rest & 0x0F).unwrap_or_default();
    rest >>= 4;
    while rest != 0 {
        pack.push(byte | CONTINUES);
        byte = u8::try_from(rest & 0x7F).unwrap_or_default();
        rest >>= 7;
    }
    pack.push(byte);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headers_round_trip_across_every_continuation_boundary() {
        // Catches a size whose first group is taken as 7 bits rather than 4, groups shifted by 7 from the start, and a
        // continuation bit left on the last byte or off a middle one.
        for size in [0, 15, 16, 2047, 2048, 262_143, 262_144, usize::MAX >> 1] {
            for kind in [ObjectKind::Commit, ObjectKind::Tree, ObjectKind::Blob, ObjectKind::Tag] {
                let mut header = Vec::new();
                write_header(&mut header, kind, size);
                assert_eq!(read_header(&header, 0), Ok((EntryType::Whole(kind), size, header.len())), "{size}");
            }
        }
        // Tripwire: Git's header of a 685-byte blob, `0xbd 0x2a`. Catches the type in the wrong bits.
        let mut header = Vec::new();
        write_header(&mut header, ObjectKind::Blob, 685);
        assert_eq!(header, [0xBD, 0x2A]);
    }

    #[test]
    fn unknown_types_overflowing_sizes_and_cut_headers_are_refused() {
        // Catches the reserved codes 0 and 5 read as a kind, a size that wraps past 64 bits into a small one, and a
        // header whose continuation runs off the end.
        assert_eq!(read_header(&[0x00], 7), Err(PackFormatError::UnknownType { offset: 7, type_code: 0 }));
        assert_eq!(read_header(&[0x50], 7), Err(PackFormatError::UnknownType { offset: 7, type_code: 5 }));
        assert_eq!(read_header(&[0xEF, 0x01], 3), Ok((EntryType::OfsDelta, 31, 2)));
        assert_eq!(read_header(&[0x70], 3), Ok((EntryType::RefDelta, 0, 1)));
        assert_eq!(read_header(&[0xBF, 0xFF], 2), Err(PackFormatError::Truncated { offset: 2 }));
        assert_eq!(read_header(&[], 2), Err(PackFormatError::Truncated { offset: 2 }));
        let overflowing = [0xBF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x7F];
        assert_eq!(read_header(&overflowing, 1), Err(PackFormatError::SizeOverflow { offset: 1 }));
    }
}
