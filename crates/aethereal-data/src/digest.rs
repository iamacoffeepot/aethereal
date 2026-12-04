//! What names bytes by their content: the BLAKE3 hash of them (ADR-0014, ADR-0039).

use crate::{Key, Plain};
use core::fmt;
use core::str::from_utf8;

/// The BLAKE3 hash of some bytes (ADR-0014, ADR-0039): a blob's content hash, kept with the blob, and the name of a
/// stored binary, one hash for one build. Two runs of the same bytes have the same digest, in any engine. JSON writes
/// it as 64 lowercase hexadecimal digits (ADR-0007), and the store's host names an entry's file with the same digits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Plain)]
pub struct Digest([u8; 32]);

/// A set of digests, or a map keyed by them, is written in the order of their bytes.
impl Key for Digest {}

impl Digest {
    /// The digest of `bytes`.
    #[must_use]
    pub fn of(bytes: &[u8]) -> Self {
        Self(*blake3::hash(bytes).as_bytes())
    }

    /// The digest whose 32 bytes are `bytes`: for one hashed elsewhere, such as a guest's host (ADR-0015) or a
    /// streaming hasher over a file.
    #[must_use]
    pub const fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    /// Its 32 bytes.
    #[must_use]
    pub const fn bytes(self) -> [u8; 32] {
        self.0
    }

    /// The digest the 64 lowercase hexadecimal digits of `text` spell: none when they spell none.
    #[must_use]
    pub fn from_hex(text: &str) -> Option<Self> {
        let digits = text.as_bytes();
        if digits.len() != 64 {
            return None;
        }

        let mut bytes = [0; 32];
        for (byte, pair) in bytes.iter_mut().zip(digits.chunks_exact(2)) {
            *byte = (digit(pair[0])? << 4) | digit(pair[1])?;
        }

        Some(Self(bytes))
    }
}

/// The value of one lowercase hexadecimal digit: none when `byte` is not one.
const fn digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        _ => None,
    }
}

/// The lowercase hexadecimal digits, each at its value.
const HEX_DIGITS: &[u8; 16] = b"0123456789abcdef";

/// The 64 lowercase hexadecimal digits of the digest, written as one piece: a store names a binary by them in every
/// `Place` it writes, and formatting each byte on its own took ten times as long.
impl fmt::Display for Digest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut digits = [0; 64];
        for (pair, byte) in digits.chunks_exact_mut(2).zip(self.0) {
            pair[0] = HEX_DIGITS[usize::from(byte >> 4)];
            pair[1] = HEX_DIGITS[usize::from(byte & 0x0F)];
        }

        // Hexadecimal digits are ASCII, so this never fails.
        f.write_str(from_utf8(&digits).unwrap_or_default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::string::ToString;

    /// BLAKE3's digest of no bytes, from its published test vectors.
    const EMPTY: &str = "af1349b9f5f9a1a6a0404dea36dcc9499bcb25c9adc112b7cc9a93cae41f3262";

    #[test]
    fn digest_of_bytes_is_blake3() {
        // Catches another hash, or a keyed or derived BLAKE3 mode, behind `of`.
        // Tripwire: a digest names stored binaries on disk, so the function that computes it never changes.
        assert_eq!(Digest::of(&[]).to_string(), EMPTY);
    }

    #[test]
    fn hex_round_trips() {
        // Catches a reader and printer that disagree on digit order or case.
        let digest = Digest::of(b"aethereal");
        assert_eq!(Digest::from_hex(&digest.to_string()), Some(digest));
    }

    #[test]
    fn malformed_hex_is_none() {
        // Catches a reader that accepts uppercase, a stray character, or a length other than 64.
        let upper = EMPTY.to_ascii_uppercase();
        let stray = EMPTY.replacen('a', "g", 1);
        for text in [upper.as_str(), stray.as_str(), &EMPTY[..62], &EMPTY[..63], ""] {
            assert_eq!(Digest::from_hex(text), None, "{text}");
        }
        assert_eq!(Digest::from_hex(&[EMPTY, "00"].concat()), None);
    }

    #[cfg(feature = "json")]
    #[test]
    fn json_is_the_hex_string() {
        // Catches a shape that JSON writes as anything but the 64 digits `Display` prints (ADR-0007), which the store's
        // tools read and write.
        use crate::{Budget, Schema, SchemaNodes, from_bytes, from_json, to_bytes, to_json};
        use alloc::format;

        let schema = SchemaNodes::of(&<Digest as Schema>::SHAPE);
        let digest = Digest::of(&[]);
        let bytes = to_bytes(&digest).unwrap_or_default();
        let json = to_json(&schema, &bytes, &mut Budget::new(1024)).unwrap_or_default();
        assert_eq!(json, format!("\"{EMPTY}\""));

        let back = from_json(&schema, &json, &mut Budget::new(1024)).unwrap_or_default();
        assert_eq!(from_bytes::<Digest>(&back, &mut Budget::new(32)), Ok(digest));
    }
}
