//! The framing Git hashes and stores every object in: `"<kind> <length>\0<body>"` (ADR-0068).

use crate::git::ObjectKind;
use alloc::vec::Vec;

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

/// The object of `kind` whose body is `body`, framed as Git hashes and stores it: `"<kind> <length>\0<body>"`.
#[must_use]
pub fn frame_object(kind: ObjectKind, body: &[u8]) -> Vec<u8> {
    let header = ObjectHeader::new(kind, body.len());
    let mut framed = Vec::with_capacity(header.as_bytes().len() + body.len());
    framed.extend_from_slice(header.as_bytes());
    framed.extend_from_slice(body);
    framed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_framed_object_is_its_kind_its_length_and_its_body() {
        // Tripwire: the framing of `hello world\n` as a blob. Catches a length written in another base, padded, or
        // counted with the header.
        assert_eq!(frame_object(ObjectKind::Blob, b"hello world\n"), b"blob 12\0hello world\n");
        assert_eq!(frame_object(ObjectKind::Tree, b""), b"tree 0\0");
    }
}
