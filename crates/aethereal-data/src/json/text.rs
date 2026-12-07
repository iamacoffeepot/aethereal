//! `Json`: a JSON value carried as its text, as plain data (ADR-0038).

use super::tree::{Tree, Value};
use super::{JsonError, JsonFault, compact, reader};
use crate::plain::{read_text, write_text};
use crate::{
    Boundary, Budget, Decode, DecodeError, Element, Encode, EncodeError, Plain, Reader, Schema, Shape, Str, Writer,
};
use alloc::string::String;

/// A JSON value, carried as its text (ADR-0038).
///
/// Its bytes are a string's, and its text is always one JSON value (RFC 8259), kept as it was given: it is checked
/// where a `Json` is made and where one is decoded, so `to_json` can write it as it is. The text is a [`Str`]
/// (ADR-0062), so a `Json` clones without copying.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Json(Str);

impl Json {
    /// The empty object, `{}`: nothing is allocated.
    #[must_use]
    pub const fn empty_object() -> Self {
        Self(Str::from_static("{}"))
    }

    /// The empty array, `[]`: nothing is allocated.
    #[must_use]
    pub const fn empty_array() -> Self {
        Self(Str::from_static("[]"))
    }

    /// `null`: nothing is allocated.
    #[must_use]
    pub const fn null() -> Self {
        Self(Str::from_static("null"))
    }

    /// The value `text` states, its text copied as written; what the reader holds while checking is charged to
    /// `budget`.
    ///
    /// # Errors
    ///
    /// The reader's refusal when `text` is not one JSON value, and a decode fault when the budget is spent.
    pub fn parse(text: impl AsRef<str>, budget: &mut Budget) -> Result<Self, JsonError> {
        let text = text.as_ref();
        reader::read(text, budget)?;

        Ok(Self(Str::copy_str(text)))
    }

    /// The value `text` states, its text kept as written and not copied; what the reader holds while checking is
    /// charged to `budget`.
    ///
    /// # Errors
    ///
    /// The reader's refusal when `text` is not one JSON value, and a decode fault when the budget is spent.
    pub fn parse_str(text: Str, budget: &mut Budget) -> Result<Self, JsonError> {
        reader::read(&text, budget)?;

        Ok(Self(text))
    }

    /// The value `value`, a part of `tree`, as a value of its own: written compact, its object members in name order,
    /// as the tree holds them. It is one JSON value by construction, so it is not read again.
    #[must_use]
    pub fn of_value(tree: &Tree<'_>, value: &Value<'_>) -> Self {
        let mut text = String::new();
        compact::write(tree, value, &mut text);

        Self(Str::from_owned(text))
    }

    /// The value whose text `to_json` wrote: one JSON value by construction, so it is not read again.
    pub(crate) fn written(text: String) -> Self {
        Self(Str::from_owned(text))
    }

    /// The value's JSON text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The value's JSON text, shared.
    #[must_use]
    pub const fn as_shared(&self) -> &Str {
        &self.0
    }

    /// The value's JSON text, kept.
    #[must_use]
    pub fn into_str(self) -> Str {
        self.0
    }
}

/// Refuses `text` that is not one JSON value with `DecodeError::InvalidJson`; what the reader holds is charged to
/// `budget`, and a spent budget is refused as such.
pub(super) fn check(text: &str, budget: &mut Budget) -> Result<(), DecodeError> {
    let Err(error) = reader::read(text, budget) else {
        return Ok(());
    };
    if let JsonFault::Decode(inner) = error.fault() {
        return Err(inner);
    }

    Err(DecodeError::InvalidJson)
}

impl Schema for Json {
    const SHAPE: Shape = Shape::Json;
}

impl<B: Boundary> Encode<B> for Json {
    fn encode(&self, out: &mut Writer<'_, B>) -> Result<(), EncodeError> {
        write_text(out.bytes(), &self.0)
    }
}

impl<B: Boundary> Decode<B> for Json {
    fn decode(input: &mut Reader<'_, B>) -> Result<Self, DecodeError> {
        let text = read_text(input)?;
        check(text, input.budget())?;

        Ok(Self(Str::copy_str(text)))
    }
}

impl Plain for Json {}

impl<B: Boundary> Element<B> for Json {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{from_bytes, to_bytes};
    use alloc::vec::Vec;

    /// `text`'s bytes as a string's: its count, then its UTF-8.
    fn string_bytes(text: &str) -> Vec<u8> {
        let Ok(bytes) = to_bytes(&String::from(text)) else {
            panic!("a string encodes");
        };

        bytes
    }

    #[test]
    fn text_that_is_not_one_value_is_refused_where_made() {
        // Catches a constructor that takes any text, which `to_json` would then write as invalid JSON.
        let refusals = ["", "{", "{\"a\":1,\"a\":2}", "1 2", "'a'", "nul"];
        for text in refusals {
            let mut budget = Budget::new(1024);
            let made = Json::parse(text, &mut budget);
            let is_text_fault = matches!(made.map_err(|error| error.fault()), Err(JsonFault::Text { .. }));
            assert!(is_text_fault, "the text `{text}`");
        }
    }

    #[test]
    fn text_is_kept_as_written() {
        // Catches a constructor or an encoder that rewrites the text: compacts it, reorders members, or quotes it.
        let text = " {\"b\": 1, \"a\": [true]} ";
        let mut budget = Budget::new(1024);
        let Ok(made) = Json::parse(text, &mut budget) else {
            panic!("the text is JSON");
        };
        assert_eq!(made.as_str(), text);
        assert_eq!(to_bytes(&made), Ok(string_bytes(text)));
    }

    #[test]
    fn a_part_of_a_read_tree_is_its_own_value() {
        // Catches the whole tree written for one of its parts, and a part re-quoted or left with the input's spacing.
        let text = r#"{"keep": {"z": [1, "two"], "a": null}, "drop": true}"#;
        let Ok(tree) = reader::read(text, &mut Budget::new(1024)) else {
            panic!("the text is JSON");
        };
        let Value::Object(members) = tree.root() else {
            panic!("the root is an object");
        };
        let Some(keep) = tree.member(*members, "keep") else {
            panic!("the object holds `keep`");
        };
        assert_eq!(Json::of_value(&tree, keep).as_str(), r#"{"a":null,"z":[1,"two"]}"#);
    }

    #[test]
    fn the_constant_values_are_json_and_encode_as_parsed_text_does() {
        // Catches a constant whose text is not JSON, as nothing reads it where it is made, or one encoded otherwise than
        // the same text parsed.
        for (constant, text) in [(Json::empty_object(), "{}"), (Json::empty_array(), "[]"), (Json::null(), "null")] {
            let mut budget = Budget::new(1024);
            assert_eq!(Json::parse(text, &mut budget).as_ref(), Ok(&constant));
            assert_eq!(to_bytes(&constant), Ok(string_bytes(text)));
            assert_eq!(from_bytes::<Json>(&string_bytes(text), &mut budget), Ok(constant));
        }
    }

    #[test]
    fn a_shared_text_is_kept_without_a_copy() {
        // Catches `parse_str` copying the text it was handed, or `into_str` handing back another.
        let text = Str::copy_str("[\"a longer text than fits inline in a str\"]");
        let mut budget = Budget::new(1024);
        let Ok(made) = Json::parse_str(text.clone(), &mut budget) else {
            panic!("the text is JSON");
        };
        assert_eq!(made.as_shared().as_ptr(), text.as_ptr());
        assert_eq!(made.into_str().as_ptr(), text.as_ptr());
        assert!(Json::parse_str(Str::from_static("[1,"), &mut budget).is_err());
    }

    #[test]
    fn decoding_text_that_is_not_one_value_is_refused() {
        // Catches a decoder that checks only UTF-8, as a string's does, and so builds a `Json` that is not JSON.
        let mut budget = Budget::new(1024);
        assert_eq!(from_bytes::<Json>(&string_bytes("[1,"), &mut budget), Err(DecodeError::InvalidJson));
    }

    #[test]
    fn a_spent_budget_is_refused_as_spent() {
        // Catches a check that reports a spent budget as text that is not JSON, hiding why the decode stopped.
        let bytes = string_bytes("[[[[[[[[[[]]]]]]]]]]");
        let mut budget = Budget::new(bytes.len() + 8);
        let decoded = from_bytes::<Json>(&bytes, &mut budget);
        let is_spent = matches!(decoded, Err(DecodeError::BudgetExceeded { .. }));
        assert!(is_spent, "{decoded:?}");
    }
}
