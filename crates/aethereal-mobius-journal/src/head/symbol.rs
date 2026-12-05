//! `Symbol`: the name of a mutable head (ADR-0063).

use aethereal_data::{
    Boundary, Decode, DecodeError, Element, Encode, EncodeError, FixedStr, Key, Plain, Reader, Schema, Shape, Writer,
};
use core::error::Error;
use core::fmt;

/// The most bytes a symbol holds.
const MAX_BYTES: usize = 128;

/// The name of a mutable head: 1 to 128 ASCII graphic bytes, `0x21` to `0x7E` (ADR-0063).
///
/// It is held inline, `Copy`, and crosses mail as its text. Every byte is a printable ASCII character other than
/// space, so a symbol has one spelling: no whitespace, no control character, and no two Unicode forms of one name.
/// It equals and orders as its exact bytes: case matters, and punctuation such as `/`, `.`, and `-` is only a
/// character, with no meaning as a path. Text that does not conform is refused where a symbol is made and where one is
/// read, never repaired.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Symbol(FixedStr<MAX_BYTES>);

impl Symbol {
    /// The symbol `text`, for a constant.
    ///
    /// # Panics
    ///
    /// Panics when `text` does not conform; in a constant that stops the build.
    ///
    /// ```
    /// use aethereal_mobius_journal::Symbol;
    ///
    /// const MAIN: Symbol = Symbol::new("builds/main");
    /// ```
    ///
    /// ```compile_fail,E0080
    /// use aethereal_mobius_journal::Symbol;
    ///
    /// const SPACED: Symbol = Symbol::new("two words");
    /// ```
    #[must_use]
    pub const fn new(text: &'static str) -> Self {
        assert!(check(text).is_ok(), "a symbol is 1 to 128 ASCII graphic bytes, `0x21` to `0x7E`");
        Self(FixedStr::from_static(text))
    }

    /// The symbol `text`, made at run time.
    pub fn parse(text: &str) -> Result<Self, SymbolError> {
        check(text)?;
        FixedStr::try_from_str(text).map(Self).map_err(|refused| SymbolError::TooLong { length: refused.length() })
    }

    /// The symbol's text.
    #[must_use]
    pub const fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

/// Whether `text` is a symbol: the one statement of the rule. The length is checked before any byte, so overlong text
/// is refused as overlong whatever it holds.
const fn check(text: &str) -> Result<(), SymbolError> {
    let bytes = text.as_bytes();
    if bytes.is_empty() {
        return Err(SymbolError::Empty);
    }

    if bytes.len() > MAX_BYTES {
        return Err(SymbolError::TooLong { length: bytes.len() });
    }

    let mut at = 0;
    while at < bytes.len() {
        let byte = bytes[at];
        if !byte.is_ascii_graphic() {
            return Err(SymbolError::NotAsciiGraphic { at, byte });
        }
        at += 1;
    }

    Ok(())
}

impl fmt::Display for Symbol {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Why text is not a [`Symbol`] (ADR-0063).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SymbolError {
    /// The text is empty.
    Empty,
    /// The text is longer than the 128 bytes a symbol holds.
    TooLong {
        /// The bytes of the text.
        length: usize,
    },
    /// The text holds a byte outside `0x21` to `0x7E`: a space, a control character, or a byte of a non-ASCII
    /// character.
    NotAsciiGraphic {
        /// Where the byte is.
        at: usize,
        /// The byte.
        byte: u8,
    },
}

impl SymbolError {
    /// The rule the text broke, as a reader is told it.
    #[must_use]
    pub const fn rule(&self) -> &'static str {
        match self {
            Self::Empty => "a symbol is not empty",
            Self::TooLong { .. } => "a symbol is at most 128 bytes",
            Self::NotAsciiGraphic { .. } => "a symbol is ASCII graphic bytes, `0x21` to `0x7E`",
        }
    }
}

impl fmt::Display for SymbolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("a symbol is empty"),
            Self::TooLong { length } => write!(f, "a symbol of {length} bytes is longer than {MAX_BYTES}"),
            Self::NotAsciiGraphic { at, byte } => {
                write!(f, "a symbol holds the byte {byte:#04x} at {at}, which is not ASCII graphic")
            }
        }
    }
}

impl Error for SymbolError {}

impl Schema for Symbol {
    const SHAPE: Shape = Shape::String;
}

impl<B: Boundary> Encode<B> for Symbol {
    fn encode(&self, out: &mut Writer<'_, B>) -> Result<(), EncodeError> {
        self.0.encode(out)
    }
}

/// Reads the text and checks it again, refusing what does not conform. Overlong text is refused from its count, as
/// the symbol's own rule, before the text is taken.
impl<B: Boundary> Decode<B> for Symbol {
    fn decode(input: &mut Reader<'_, B>) -> Result<Self, DecodeError> {
        let count = input.input().first_chunk::<4>().map_or(0, |count| u32::from_le_bytes(*count));
        if count as usize > MAX_BYTES {
            let error = SymbolError::TooLong { length: count as usize };
            return Err(DecodeError::Refused { name: "Symbol", rule: error.rule() });
        }

        let text = FixedStr::<MAX_BYTES>::decode(input)?;
        Self::parse(text.as_str()).map_err(|error| DecodeError::Refused { name: "Symbol", rule: error.rule() })
    }
}

impl Plain for Symbol {}

impl<B: Boundary> Element<B> for Symbol {}

/// Written as its text, and ordered as that text is.
impl Key for Symbol {}

#[cfg(test)]
mod tests {
    use super::*;
    use aethereal_data::{Budget, from_bytes, to_bytes};
    use alloc::string::String;
    use alloc::vec::Vec;

    /// `text` read back as a symbol from the bytes of the same text written as a string.
    fn decoded(text: &str) -> Result<Symbol, DecodeError> {
        let bytes = to_bytes(&String::from(text)).unwrap_or_default();
        from_bytes::<Symbol>(&bytes, &mut Budget::new(1024))
    }

    #[test]
    fn the_length_limit_is_128_bytes() {
        // Catches an off-by-one at 128.
        let fits = "a".repeat(128);
        assert_eq!(Symbol::parse(&fits).map(|symbol| symbol.as_str() == fits), Ok(true));
        assert_eq!(Symbol::parse(&"a".repeat(129)), Err(SymbolError::TooLong { length: 129 }));
    }

    #[test]
    fn overlong_is_refused_before_its_bytes_are_read() {
        // Catches a scan that reports a byte past the limit rather than the length.
        assert_eq!(Symbol::parse(&" ".repeat(129)), Err(SymbolError::TooLong { length: 129 }));
    }

    #[test]
    fn empty_is_refused() {
        // Catches a rule that checks only the upper bound.
        assert_eq!(Symbol::parse(""), Err(SymbolError::Empty));
    }

    #[test]
    fn space_and_control_bytes_are_refused() {
        // Catches a range that starts at `0x20`, so space is let in, or ends past `0x7E`, so DEL is, and a check of
        // the ends of the text alone.
        let refused = |at, byte| Err(SymbolError::NotAsciiGraphic { at, byte });
        assert_eq!(Symbol::parse("a b"), refused(1, b' '));
        assert_eq!(Symbol::parse("a\tb"), refused(1, b'\t'));
        assert_eq!(Symbol::parse("\n"), refused(0, b'\n'));
        assert_eq!(Symbol::parse("ab\0"), refused(2, 0));
        assert_eq!(Symbol::parse("a\u{7f}"), refused(1, 0x7f));
    }

    #[test]
    fn non_ascii_text_is_refused() {
        // Catches a rule that reads characters rather than bytes, so letters, Unicode spaces, or controls past ASCII
        // are let in.
        let refused = |at, byte| Err(SymbolError::NotAsciiGraphic { at, byte });
        assert_eq!(Symbol::parse("caf\u{e9}"), refused(3, 0xc3));
        assert_eq!(Symbol::parse("a\u{a0}"), refused(1, 0xc2));
        assert_eq!(Symbol::parse("\u{3000}"), refused(0, 0xe3));
        assert_eq!(Symbol::parse("a\u{85}"), refused(1, 0xc2));
    }

    #[test]
    fn case_and_punctuation_are_kept_exactly() {
        // Catches a symbol that folds case or reads punctuation as path structure, so two heads become one, and a
        // range that refuses a graphic byte at either end, `!` or `~`.
        let names = ["main", "Main", "bloomery/desk", "v1.0-alpha", "v1_0-alpha", "!~"];
        let symbols: Vec<Symbol> = names.iter().filter_map(|name| Symbol::parse(name).ok()).collect();
        assert_eq!(symbols.iter().map(Symbol::as_str).collect::<Vec<_>>(), names);
        for (index, symbol) in symbols.iter().enumerate() {
            assert!(symbols[index + 1..].iter().all(|other| other != symbol), "{symbol}");
        }
    }

    #[test]
    fn a_symbol_reads_back() {
        // Catches a decoder that disagrees with the encoder on the text's layout.
        let symbol = Symbol::new("builds/main");
        let bytes = to_bytes(&symbol).unwrap_or_default();
        assert_eq!(from_bytes::<Symbol>(&bytes, &mut Budget::new(0)), Ok(symbol));
    }

    #[test]
    fn decode_refuses_what_parse_refuses() {
        // Catches a decoder that trusts the bytes, so a symbol read back holds what no constructor would make.
        let refused = |rule| Err(DecodeError::Refused { name: "Symbol", rule });
        assert_eq!(decoded(""), refused("a symbol is not empty"));
        assert_eq!(decoded("a b"), refused("a symbol is ASCII graphic bytes, `0x21` to `0x7E`"));
        assert_eq!(decoded("caf\u{e9}"), refused("a symbol is ASCII graphic bytes, `0x21` to `0x7E`"));
        assert_eq!(decoded(&"a".repeat(129)), refused("a symbol is at most 128 bytes"));
        assert_eq!(decoded("v1.0-alpha"), Ok(Symbol::new("v1.0-alpha")));
    }
}
