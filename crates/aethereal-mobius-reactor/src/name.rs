//! `ViewName` and `ReactorName`: a view's and a reactor's name within its bundle and its deployment (ADR-0065, §2).
//!
//! Each is spelled as a key's name is (ADR-0008), so a view's name is also the key of the actor that serves it.

use aethereal_data::{
    Boundary, Decode, DecodeError, Element, Encode, EncodeError, FixedStr, Key, KeyName, Plain, Reader, Schema, Shape,
    TypedKey, Writer,
};
use core::error::Error;
use core::fmt;

/// The most bytes a view's or a reactor's name holds.
const MOST_BYTES: usize = 64;

/// What a name's text is held to, as a panic or a refusal says it.
const RULE: &str = "a view or reactor name is 1 to 64 bytes: a lowercase letter or a digit, then lowercase letters, digits, `_`, `-`, \
     and `.`";

/// A view's name within its bundle and its deployment: 1 to 64 ASCII bytes, a lowercase letter or a digit, then
/// lowercase letters, digits, `.`, `_`, and `-`, as a key's name is spelled (ADR-0008, ADR-0065).
///
/// It is written as its text, and ordered as its text is. It is a [`TypedKey`], so the actor serving a view is keyed by
/// its name.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ViewName(FixedStr<MOST_BYTES>);

impl ViewName {
    /// The name written as `name`, for a constant.
    ///
    /// # Panics
    ///
    /// Panics when `name` does not spell a view's name; in a constant that stops the build.
    ///
    /// ```rust
    /// use aethereal_mobius_reactor::ViewName;
    ///
    /// const TASKS: ViewName = ViewName::new("tasks.open-2");
    /// assert_eq!(TASKS.as_str(), "tasks.open-2");
    /// ```
    ///
    /// ```compile_fail
    /// use aethereal_mobius_reactor::ViewName;
    ///
    /// const UPPER: ViewName = ViewName::new("Tasks");
    /// ```
    ///
    /// ```compile_fail
    /// use aethereal_mobius_reactor::ViewName;
    ///
    /// const EMPTY: ViewName = ViewName::new("");
    /// ```
    #[must_use]
    pub const fn new(name: &'static str) -> Self {
        match Self::parse(name) {
            Ok(name) => name,
            Err(NameError) => panic!("{}", RULE),
        }
    }

    /// The name `text` spells.
    ///
    /// # Errors
    ///
    /// [`NameError`] when `text` does not spell a view's name.
    ///
    /// ```rust
    /// use aethereal_mobius_reactor::{NameError, ViewName};
    ///
    /// assert_eq!(ViewName::parse("tasks"), Ok(ViewName::new("tasks")));
    /// assert_eq!(ViewName::parse("open tasks"), Err(NameError));
    /// ```
    pub const fn parse(text: &str) -> Result<Self, NameError> {
        match spelled(text) {
            Ok(text) => Ok(Self(text)),
            Err(error) => Err(error),
        }
    }

    /// The name's text.
    #[must_use]
    pub const fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

/// A view is keyed by its name, written as the key's name it already spells.
impl TypedKey for ViewName {
    fn to_name(&self) -> KeyName {
        let Some(name) = KeyName::parse(self.as_str()) else {
            unreachable!("a view's name is spelled as a key's name is");
        };

        name
    }

    fn from_name(name: &KeyName) -> Option<Self> {
        Self::parse(name.as_str()).ok()
    }
}

/// A reactor's name within its bundle and its deployment: 1 to 64 ASCII bytes, a lowercase letter or a digit, then
/// lowercase letters, digits, `.`, `_`, and `-`, as a key's name is spelled (ADR-0008, ADR-0065).
///
/// It is written as its text, and ordered as its text is.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ReactorName(FixedStr<MOST_BYTES>);

impl ReactorName {
    /// The name written as `name`, for a constant.
    ///
    /// # Panics
    ///
    /// Panics when `name` does not spell a reactor's name; in a constant that stops the build.
    ///
    /// ```rust
    /// use aethereal_mobius_reactor::ReactorName;
    ///
    /// const REVIEW: ReactorName = ReactorName::new("review.on-patch");
    /// assert_eq!(REVIEW.as_str(), "review.on-patch");
    /// ```
    ///
    /// ```compile_fail
    /// use aethereal_mobius_reactor::ReactorName;
    ///
    /// const FLAG: ReactorName = ReactorName::new("-review");
    /// ```
    ///
    /// ```compile_fail
    /// use aethereal_mobius_reactor::ReactorName;
    ///
    /// const EMPTY: ReactorName = ReactorName::new("");
    /// ```
    #[must_use]
    pub const fn new(name: &'static str) -> Self {
        match Self::parse(name) {
            Ok(name) => name,
            Err(NameError) => panic!("{}", RULE),
        }
    }

    /// The name `text` spells.
    ///
    /// # Errors
    ///
    /// [`NameError`] when `text` does not spell a reactor's name.
    ///
    /// ```rust
    /// use aethereal_mobius_reactor::{NameError, ReactorName};
    ///
    /// assert_eq!(ReactorName::parse("review"), Ok(ReactorName::new("review")));
    /// assert_eq!(ReactorName::parse("Review"), Err(NameError));
    /// ```
    pub const fn parse(text: &str) -> Result<Self, NameError> {
        match spelled(text) {
            Ok(text) => Ok(Self(text)),
            Err(error) => Err(error),
        }
    }

    /// The name's text.
    #[must_use]
    pub const fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

/// The text of the name `text` spells, checked by the rule a key's name is.
const fn spelled(text: &str) -> Result<FixedStr<MOST_BYTES>, NameError> {
    if !KeyName::spells(text.as_bytes()) {
        return Err(NameError);
    }

    // A key's name is at most as long as a view's or a reactor's, so text that spells one fits.
    match FixedStr::try_from_str(text) {
        Ok(text) => Ok(text),
        Err(_) => Err(NameError),
    }
}

/// What a name implements beside its constructors: its printing, its plain layout, which refuses text that does not
/// spell one, and its order as a key.
macro_rules! named {
    ($name:ident) => {
        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(self.as_str())
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.debug_tuple(stringify!($name)).field(&self.as_str()).finish()
            }
        }

        impl Schema for $name {
            const SHAPE: Shape = Shape::String;
        }

        impl<B: Boundary> Encode<B> for $name {
            fn encode(&self, out: &mut Writer<'_, B>) -> Result<(), EncodeError> {
                self.0.encode(out)
            }
        }

        /// Reads the text, and refuses it when it does not spell a name.
        impl<B: Boundary> Decode<B> for $name {
            fn decode(input: &mut Reader<'_, B>) -> Result<Self, DecodeError> {
                let text = FixedStr::<MOST_BYTES>::decode(input)?;

                Self::parse(text.as_str())
                    .map_err(|NameError| DecodeError::Refused { name: stringify!($name), rule: RULE })
            }
        }

        impl Plain for $name {}

        impl<B: Boundary> Element<B> for $name {}

        /// A set of names, or a map keyed by them, is written in the order of their text.
        impl Key for $name {}
    };
}

named!(ViewName);
named!(ReactorName);

/// Text that does not spell a view's or a reactor's name (ADR-0065).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NameError;

impl fmt::Display for NameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(RULE)
    }
}

impl Error for NameError {}

#[cfg(test)]
mod tests {
    use super::*;
    use aethereal_data::{Budget, from_bytes, to_bytes};
    use alloc::string::String;

    /// `text` written as plain text, read back as a `T`.
    fn decoded<T: Plain>(text: &str) -> Result<T, DecodeError> {
        let Ok(bytes) = to_bytes(&String::from(text)) else {
            panic!("text encodes");
        };
        from_bytes(&bytes, &mut Budget::new(0))
    }

    #[test]
    fn a_name_reads_back_as_written_and_a_misspelled_one_is_refused() {
        // Catches a decoder that takes text the constructor refuses, so a manifest or an event names a view or a
        // reactor no bundle can declare, or one that refuses a name at the length limit.
        let longest = "v".repeat(64);
        assert_eq!(decoded::<ViewName>(&longest).map(|name| name.as_str() == longest), Ok(true));
        assert_eq!(decoded::<ReactorName>(&longest).map(|name| name.as_str() == longest), Ok(true));
        for text in ["", ".a", "-a", "A", "a b", "\u{e9}", &"v".repeat(65)] {
            assert!(matches!(decoded::<ViewName>(text), Err(DecodeError::Refused { .. })), "`{text}`");
            assert!(matches!(decoded::<ReactorName>(text), Err(DecodeError::Refused { .. })), "`{text}`");
        }
    }

    #[test]
    fn a_view_name_keys_its_actor_by_the_same_text() {
        // Catches a typed key whose name reads back as another view, so a query reaches the wrong view's actor.
        let tasks = ViewName::new("tasks.open");
        assert_eq!(tasks.to_name(), KeyName::new("tasks.open"));
        assert_eq!(ViewName::from_name(&tasks.to_name()), Some(tasks));
    }
}
