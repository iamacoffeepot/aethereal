//! The framing Git hashes and stores every object in: `"<kind> <length>\0<body>"` (ADR-0068).

use super::GitObjectError;
use crate::git::ObjectKind;
use alloc::vec::Vec;
use core::str::from_utf8;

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

/// The kind and body of the framed object `framed`, checked strictly: a known kind word, one space, a decimal length
/// with no sign and no leading zero, a NUL, and exactly that many bytes of body after it.
pub fn unframe_object(framed: &[u8]) -> Result<(ObjectKind, &[u8]), GitObjectError> {
    let Some(nul) = framed.iter().position(|&byte| byte == 0) else {
        return Err(GitObjectError::MalformedFrame);
    };
    let (header, body) = (&framed[..nul], &framed[nul + 1..]);
    let Some(space) = header.iter().position(|&byte| byte == b' ') else {
        return Err(GitObjectError::MalformedFrame);
    };
    let (word, digits) = (&header[..space], &header[space + 1..]);
    let kind = from_utf8(word).ok().and_then(ObjectKind::parse).ok_or(GitObjectError::UnknownKind)?;
    let declared_bytes = parse_length(digits).ok_or(GitObjectError::MalformedLength)?;

    if declared_bytes != body.len() {
        return Err(GitObjectError::LengthMismatch { declared_bytes, actual_bytes: body.len() });
    }

    Ok((kind, body))
}

/// The length `digits` spells in decimal: none when it is empty, holds a non-digit, starts with a zero but is not `0`,
/// or overflows.
fn parse_length(digits: &[u8]) -> Option<usize> {
    let is_padded = digits.len() > 1 && digits.first() == Some(&b'0');

    if digits.is_empty() || is_padded {
        return None;
    }

    digits.iter().try_fold(0_usize, |length, &digit| {
        let value = digit.is_ascii_digit().then(|| usize::from(digit - b'0'))?;
        length.checked_mul(10)?.checked_add(value)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_framed_object_unframes_to_its_kind_and_body() {
        // Tripwire: the framing of `hello world\n` as a blob. Catches a length written in another base, padded, or
        // counted with the header, and an unframer that returns the header with the body.
        let framed = frame_object(ObjectKind::Blob, b"hello world\n");
        assert_eq!(framed, b"blob 12\0hello world\n");
        assert_eq!(unframe_object(&framed), Ok((ObjectKind::Blob, &b"hello world\n"[..])));
        assert_eq!(unframe_object(b"tree 0\0"), Ok((ObjectKind::Tree, &b""[..])));
    }

    #[test]
    fn a_frame_that_is_not_canonical_is_refused() {
        // Catches a lax length parser that takes leading zeros, a sign, or spaces (two framings of one object), and
        // an unframer that ignores trailing bytes or a short body.
        assert_eq!(unframe_object(b"blob 012\0hello world\n"), Err(GitObjectError::MalformedLength));
        assert_eq!(unframe_object(b"blob +12\0hello world\n"), Err(GitObjectError::MalformedLength));
        assert_eq!(unframe_object(b"blob \0"), Err(GitObjectError::MalformedLength));
        assert_eq!(unframe_object(b"blob 1 \0a"), Err(GitObjectError::MalformedLength));
        assert_eq!(unframe_object(b"blob 99999999999999999999999\0"), Err(GitObjectError::MalformedLength));
        assert_eq!(
            unframe_object(b"blob 11\0hello world\n"),
            Err(GitObjectError::LengthMismatch { declared_bytes: 11, actual_bytes: 12 })
        );
        assert_eq!(
            unframe_object(b"blob 13\0hello world\n"),
            Err(GitObjectError::LengthMismatch { declared_bytes: 13, actual_bytes: 12 })
        );
        assert_eq!(unframe_object(b"blobs 0\0"), Err(GitObjectError::UnknownKind));
        assert_eq!(unframe_object(b"blob 0"), Err(GitObjectError::MalformedFrame));
        assert_eq!(unframe_object(b"blob0\0"), Err(GitObjectError::MalformedFrame));
    }
}
