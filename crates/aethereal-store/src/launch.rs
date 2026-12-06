//! Launching a stored binary: a copy of it to run, and an empty `Code` for the engine it runs, its build held while
//! the asker lives (ADR-0040).

use crate::{STORE_NAME_BYTES, StoreName};
use aethereal_data::{
    Boundary, BoundedStr, Decode, DecodeError, Digest, Element, Encode, EncodeError, FixedStr, Plain, Reader, Schema,
    Shape, Str, Writer,
};
use core::fmt::{self, Write as _};

/// The most bytes of a launch copy's file name, `<name>-<n>`: a name's, a `-`, and the 20 digits of the most a count
/// reaches.
pub const LAUNCH_COPY_BYTES: usize = STORE_NAME_BYTES + 1 + 20;

/// How many hexadecimal digits a hash is written in.
const HASH_DIGITS: usize = 64;

/// The 64 lowercase hexadecimal digits of `hash`, written inline as its `Display` writes them, so writing a binary's
/// string allocates nothing.
fn hex(hash: &Digest) -> FixedStr<HASH_DIGITS> {
    let mut digits = FixedStr::empty();
    // The string holds every digit a hash writes, so the write is never refused.
    let _ = write!(digits, "{hash}");
    digits
}

/// How many hexadecimal digits of its hash name the launch copy of an entry no name points at.
const HASH_NAME_DIGITS: usize = 12;

/// The refusal of text too long to be a launch copy's name.
const REFUSED_COPY: DecodeError = DecodeError::Refused {
    name: "LaunchCopy",
    rule: "a launch copy's name is at most a name's 128 bytes, a `-`, and a count's 20 digits",
};

/// A launch copy's file name, `<name>-<n>`: `<name>` the name a launch asked by, or the first 12 hexadecimal digits of
/// a hash no name points at, and `<n>` the store's count of launches. A [`Str`], so it crosses actors in 32 bytes, with
/// no heap text when it is at most 30 bytes long (ADR-0062).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchCopy(Str);

impl LaunchCopy {
    /// The copy of the launch numbered `launch`, named for `name`.
    #[must_use]
    pub fn named(name: &StoreName, launch: u64) -> Self {
        Self(Str::from_args(format_args!("{name}-{launch}")))
    }

    /// The copy of the launch numbered `launch` of the entry `hash`, which no name points at.
    #[must_use]
    pub fn hashed(hash: &Digest, launch: u64) -> Self {
        let digits = hex(hash);
        let short = digits.get(..HASH_NAME_DIGITS).unwrap_or_default();

        Self(Str::from_args(format_args!("{short}-{launch}")))
    }

    /// The file name.
    #[must_use]
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

impl fmt::Display for LaunchCopy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl Schema for LaunchCopy {
    const SHAPE: Shape = Shape::String;
}

impl<B: Boundary> Encode<B> for LaunchCopy {
    fn encode(&self, out: &mut Writer<'_, B>) -> Result<(), EncodeError> {
        self.0.encode(out)
    }
}

impl<B: Boundary> Decode<B> for LaunchCopy {
    fn decode(input: &mut Reader<'_, B>) -> Result<Self, DecodeError> {
        // Text longer than a launch copy's name is refused before anything is allocated for it.
        let text = BoundedStr::<LAUNCH_COPY_BYTES>::decode(input).map_err(|error| match error {
            DecodeError::Refused { .. } => REFUSED_COPY,
            other => other,
        })?;

        Ok(Self(text.into_text()))
    }
}

impl Plain for LaunchCopy {}

impl<B: Boundary> Element<B> for LaunchCopy {}

/// The refusal of text that names no binary, with the rule it breaks.
const REFUSED: DecodeError = DecodeError::Refused {
    name: "Binary",
    rule: "a binary is the 64 lowercase hexadecimal digits of a hash, or a name of 1 to 128 of ASCII letters, digits, \
           `_`, `-`, and `.`",
};

/// Copy the entry `binary` names to a launch copy, a file to run, and hold the entry for as long as the asker lives:
/// asked of [`Store`](crate::Store), and answered [`Launched`]. The hold is a [`Hold`](crate::Hold)'s, and counts as the
/// entry's use. The launch also makes an empty `Code` of its own, where [`Place`](crate::Place) puts guest modules for
/// the engine it runs. The launch copy and its `Code` are removed when the asker ends, and every one is removed as the
/// store begins.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.store.launch")]
pub struct Launch {
    /// The binary to launch.
    pub binary: Binary,
}

/// A stored binary, as an asker names it: by a name pointing at it, or by its hash. A name never spells a hash, so it
/// is one string, on the wire and in JSON (ADR-0040): the hash's 64 lowercase hexadecimal digits when it is one, and
/// the name otherwise. Text that spells neither is refused where it is read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Binary {
    /// The entry the name points at.
    Named(StoreName),
    /// The entry of the hash.
    Hash(Digest),
}

impl Binary {
    /// The binary `text` names: a hash when it spells one, and a name otherwise.
    ///
    /// # Errors
    ///
    /// [`DecodeError::Refused`], naming `Binary` and its rule, when `text` spells neither.
    pub fn parse(text: &str) -> Result<Self, DecodeError> {
        let Some(hash) = Digest::from_hex(text) else {
            return StoreName::parse(text).map(Self::Named).map_err(|_| REFUSED);
        };

        Ok(Self::Hash(hash))
    }

    /// The binary `text` names, as [`Self::parse`] reads it, its name held as it is, with no copy.
    ///
    /// # Errors
    ///
    /// [`DecodeError::Refused`], naming `Binary` and its rule, when `text` spells neither.
    pub fn from_text(text: Str) -> Result<Self, DecodeError> {
        let Some(hash) = Digest::from_hex(&text) else {
            return StoreName::from_text(text).map(Self::Named).map_err(|_| REFUSED);
        };

        Ok(Self::Hash(hash))
    }
}

/// The one string that names it: the hash's 64 lowercase hexadecimal digits, or the name.
impl fmt::Display for Binary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Named(name) => name.fmt(f),
            Self::Hash(hash) => hash.fmt(f),
        }
    }
}

impl Schema for Binary {
    const SHAPE: Shape = Shape::String;
}

impl<B: Boundary> Encode<B> for Binary {
    fn encode(&self, out: &mut Writer<'_, B>) -> Result<(), EncodeError> {
        match self {
            Self::Named(name) => name.encode(out),
            Self::Hash(hash) => hex(hash).encode(out),
        }
    }
}

impl<B: Boundary> Decode<B> for Binary {
    fn decode(input: &mut Reader<'_, B>) -> Result<Self, DecodeError> {
        // Text past the most a binary's string holds is refused, as any text that names none is, before anything is
        // allocated for it.
        let text = BoundedStr::<STORE_NAME_BYTES>::decode(input).map_err(|error| match error {
            DecodeError::Refused { .. } => REFUSED,
            other => other,
        })?;

        Self::from_text(text.into_text())
    }
}

impl Plain for Binary {}

impl<B: Boundary> Element<B> for Binary {}

/// What became of a [`Launch`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.store.launched")]
pub enum Launched {
    /// The launch copy is made, and the entry held until the asker ends.
    Ready {
        /// The launch copy's absolute path on the host's machine: `running/<name>-<n>` beneath the store's directory,
        /// marked executable. `<name>` is the name the launch asked by; for a hash, the first name pointing at it in
        /// the order of their bytes, or the hash's first 12 hexadecimal digits when none does. `<n>` is the store's
        /// count of launches since it began.
        program: Str,
        /// The hash of the entry it copies.
        hash: Digest,
        /// The absolute path of the launch's `Code`, `code/<n>` beneath the store's directory: empty, and the engine's
        /// `--files.code` (ADR-0054).
        code: Str,
        /// The launch's number, `<n>`, which a [`Place`](crate::Place) names.
        launch: u64,
    },
    /// The store holds no entry of that name or hash, so nothing is held.
    NotStored,
    /// The host could not make the launch copy. The entry is held until the asker ends all the same.
    Failed,
}

#[cfg(test)]
mod tests {
    use super::*;
    use aethereal_data::{Budget, from_bytes, to_bytes};

    /// `text` written as a string and read back as a binary.
    fn decoded(text: &str) -> Result<Binary, DecodeError> {
        let Ok(bytes) = to_bytes(&String::from(text)) else {
            panic!("a string is written");
        };

        from_bytes(&bytes, &mut Budget::new(1 << 10))
    }

    #[test]
    fn a_binary_is_a_hash_when_its_string_spells_one_a_name_otherwise_and_refused_when_neither() {
        // Catches a hash read as a name, which would launch whatever a name of those digits points at, or never find
        // the entry; digits that are not a hash's (one short, or uppercase) taken for one; text that is neither let
        // through, as a name with a `/` that climbs out of the store; and a binary that does not write back as the
        // string it was read from.
        let hex = "0123456789abcdef".repeat(4);
        let Some(hash) = Digest::from_hex(&hex) else {
            panic!("the digits spell a hash");
        };
        assert_eq!(decoded(&hex), Ok(Binary::Hash(hash)));
        for name in ["engine", &hex[1..], hex.to_uppercase().as_str()] {
            let Ok(expected) = StoreName::parse(name) else {
                panic!("`{name}` is a name");
            };
            assert_eq!(decoded(name), Ok(Binary::Named(expected)), "the binary `{name}`");
        }
        for bad in ["", "a/b", "a b"] {
            assert_eq!(decoded(bad), Err(REFUSED), "the binary `{bad}`");
        }
        for text in [hex.as_str(), "engine"] {
            let Ok(binary) = decoded(text) else {
                panic!("`{text}` names a binary");
            };
            let written = to_bytes(&binary);
            let string = written.ok().and_then(|bytes| from_bytes::<String>(&bytes, &mut Budget::new(1 << 10)).ok());
            assert_eq!(string.as_deref(), Some(text), "the binary `{text}` writes as its string");
        }
    }

    #[test]
    fn a_launch_copy_longer_than_the_longest_it_is_made_is_refused_where_it_is_read() {
        // Catches the bound lost or off by one as the copy's name moved from an inline string to a `Str`: a copy read
        // from a job's bytes could then name a file of any length beneath `running/`, or the longest copy the store
        // makes, the longest name and the largest count, could not be read back.
        let Ok(longest_name) = StoreName::parse(&"a".repeat(STORE_NAME_BYTES)) else {
            panic!("the longest name is a name");
        };
        let longest = LaunchCopy::named(&longest_name, u64::MAX);
        assert_eq!(longest.as_str().len(), LAUNCH_COPY_BYTES);
        let read =
            to_bytes(&longest).ok().and_then(|bytes| from_bytes::<LaunchCopy>(&bytes, &mut Budget::new(1 << 10)).ok());
        assert_eq!(read, Some(longest), "the longest copy is read back");
        let Ok(too_long) = to_bytes(&"a".repeat(LAUNCH_COPY_BYTES + 1)) else {
            panic!("a string is written");
        };
        assert_eq!(from_bytes::<LaunchCopy>(&too_long, &mut Budget::new(1 << 10)), Err(REFUSED_COPY));
    }
}
