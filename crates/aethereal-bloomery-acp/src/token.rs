//! Each session's bearer of the stack its tools are served on: 128 bits of the host's randomness, drawn by
//! `aethereal-actor`'s [`Draw`](aethereal_actor::Draw), written as hex, and compared in constant time (ADR-0070).

use aethereal_actor::DRAWN_BYTES;
use aethereal_data::{Plain, Str};
use core::fmt;
use core::str;

/// The bytes of a bearer: 128 bits, as many as a draw takes.
const TOKEN_BYTES: usize = DRAWN_BYTES;

/// The hex digits a bearer is written in.
const DIGITS: &[u8; 16] = b"0123456789abcdef";

/// A session's bearer of the stack its tools are served on: what its agent sends as `Authorization: Bearer <hex>` on
/// each request. It is a secret, so its `Debug` writes none of it.
#[derive(Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.token")]
pub struct Token([u8; TOKEN_BYTES]);

impl fmt::Debug for Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Token(..)")
    }
}

impl Token {
    /// The bearer of `bytes`, drawn from the host's randomness.
    #[must_use]
    pub(crate) const fn of(bytes: [u8; TOKEN_BYTES]) -> Self {
        Self(bytes)
    }

    /// Its 32 lowercase hexadecimal digits.
    #[must_use]
    pub fn hex(&self) -> Str {
        let mut written = [0_u8; 2 * TOKEN_BYTES];
        for (at, byte) in self.0.iter().enumerate() {
            written[2 * at] = DIGITS[usize::from(byte >> 4)];
            written[2 * at + 1] = DIGITS[usize::from(byte & 0xf)];
        }

        Str::copy_str(str::from_utf8(&written).unwrap_or_default())
    }

    /// Whether `presented`, the text after `Bearer `, is this bearer's hex, compared in time that does not hang on
    /// where the first difference is, so a caller learns nothing of the bearer by timing its guesses.
    #[must_use]
    pub fn is_presented(&self, presented: &str) -> bool {
        let hex = self.hex();
        let is_same_length = presented.len() == hex.len();
        let difference =
            hex.bytes().zip(presented.bytes()).fold(0_u8, |difference, (held, sent)| difference | (held ^ sent));

        is_same_length && difference == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bearer_is_written_as_hex_and_only_its_own_hex_is_taken() {
        // Catches digits written high nibble last, so the agent sends a bearer the stack never matches; a prefix or an
        // extension of the hex taken, which a guess one digit at a time would find; and a bearer's bytes in its
        // `Debug`.
        let token = Token::of([0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef, 0, 0, 0, 0, 0, 0, 0xff, 0x10]);

        assert_eq!(token.hex(), "0123456789abcdef000000000000ff10");
        assert!(token.is_presented("0123456789abcdef000000000000ff10"));
        assert!(!token.is_presented("0123456789abcdef000000000000ff1"));
        assert!(!token.is_presented("0123456789abcdef000000000000ff100"));
        assert!(!token.is_presented("1123456789abcdef000000000000ff10"));
        assert!(!token.is_presented(""));
        assert_eq!(format!("{token:?}"), "Token(..)");
    }
}
