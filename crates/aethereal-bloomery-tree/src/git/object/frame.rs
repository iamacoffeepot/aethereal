//! The framing Git hashes and stores every object in: `"<kind> <length>\0<body>"` (ADR-0068).

use crate::git::ObjectKind;

/// The most bytes a header takes: the longest kind word, a space, the 20 digits of the largest length, and the NUL.
const HEADER_MAX_BYTES: usize = 32;

/// The header of a framed object, `"<kind> <length>\0"`, written without allocating.
pub(in crate::git) struct ObjectHeader {
    bytes: [u8; HEADER_MAX_BYTES],
    length_bytes: usize,
}

impl ObjectHeader {
    /// The header of an object of `kind` whose body is `body_bytes` long.
    pub(in crate::git) fn new(kind: ObjectKind, body_bytes: usize) -> Self {
        let mut digits = [0; 20];
        let mut start = digits.len();
        let mut rest = body_bytes;
        loop {
            start -= 1;
            // A remainder below 10 always fits a byte.
            digits[start] = b'0' + u8::try_from(rest % 10).unwrap_or_default();
            rest /= 10;

            if rest == 0 {
                break;
            }
        }

        let mut header = Self { bytes: [0; HEADER_MAX_BYTES], length_bytes: 0 };
        for piece in [kind.as_str().as_bytes(), b" ", &digits[start..], b"\0"] {
            header.bytes[header.length_bytes..header.length_bytes + piece.len()].copy_from_slice(piece);
            header.length_bytes += piece.len();
        }
        header
    }

    /// The bytes of the header.
    pub(in crate::git) fn as_bytes(&self) -> &[u8] {
        &self.bytes[..self.length_bytes]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_framed_object_is_headed_by_its_kind_and_its_length() {
        // Tripwire: the header Git hashes before a body of 12 bytes as a blob, and before an empty tree. Catches a
        // length written in another base, padded, or counted with the header.
        assert_eq!(ObjectHeader::new(ObjectKind::Blob, 12).as_bytes(), b"blob 12\0");
        assert_eq!(ObjectHeader::new(ObjectKind::Tree, 0).as_bytes(), b"tree 0\0");
    }
}
