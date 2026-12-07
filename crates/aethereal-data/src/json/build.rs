//! JSON text written member by member: an object's or an array's separators, its strings escaped, and its nested
//! values closed in order, so a writer of a wire format states only what each member holds.
//!
//! What is written is wire text, handed back as a [`Str`] (or as bytes, for a body sent as it is): a [`Json`] it is
//! not, as a raw member or a number's `Display` is written as given and not read again, and a name written twice is
//! not refused. A caller that needs a `Json` reads the text with [`Json::parse`].

use super::Json;
use super::escape;
use crate::{Str, base64};
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::{Display, Write as _};

/// The members of a JSON object being written, each after the first set apart by a comma.
pub struct JsonObject<'out> {
    out: &'out mut String,
    written: bool,
}

/// The elements of a JSON array being written, each after the first set apart by a comma.
pub struct JsonArray<'out> {
    out: &'out mut String,
    written: bool,
}

impl JsonObject<'_> {
    /// The text of the object `write` writes.
    #[must_use]
    pub fn build(write: impl FnOnce(&mut JsonObject<'_>)) -> Str {
        let mut out = String::new();
        JsonObject::write_on(&mut out, write);

        Str::from_owned(out)
    }

    /// The bytes of the object `write` writes, for a body sent as it is: not copied again into a [`Str`].
    #[must_use]
    pub fn build_bytes(write: impl FnOnce(&mut JsonObject<'_>)) -> Vec<u8> {
        let mut out = String::new();
        JsonObject::write_on(&mut out, write);

        out.into_bytes()
    }

    /// The text of the object `write` writes, or the error it stops at.
    ///
    /// # Errors
    ///
    /// What `write` returns; the text written up to it is dropped.
    pub fn try_build<E>(write: impl FnOnce(&mut JsonObject<'_>) -> Result<(), E>) -> Result<Str, E> {
        let mut out = String::new();
        JsonObject::write_on(&mut out, write)?;

        Ok(Str::from_owned(out))
    }

    /// The bytes of the object `write` writes, or the error it stops at, for a body sent as it is.
    ///
    /// # Errors
    ///
    /// What `write` returns; the bytes written up to it are dropped.
    pub fn try_build_bytes<E>(write: impl FnOnce(&mut JsonObject<'_>) -> Result<(), E>) -> Result<Vec<u8>, E> {
        let mut out = String::new();
        JsonObject::write_on(&mut out, write)?;

        Ok(out.into_bytes())
    }

    /// Writes the object `write` writes onto `out`, answering what `write` does.
    fn write_on<R>(out: &mut String, write: impl FnOnce(&mut JsonObject<'_>) -> R) -> R {
        out.push('{');
        let mut object = JsonObject { out, written: false };
        let answer = write(&mut object);
        object.out.push('}');

        answer
    }

    /// Starts the member `name`, and answers with the text to write its value onto.
    fn member(&mut self, name: &str) -> &mut String {
        if self.written {
            self.out.push(',');
        }
        self.written = true;
        escape::write(name, self.out);
        self.out.push(':');

        self.out
    }

    /// Writes the member `name` holding the string `value`.
    pub fn text(&mut self, name: &str, value: &str) -> &mut Self {
        escape::write(value, self.member(name));
        self
    }

    /// Writes the member `name` holding the number `value`, as its `Display` writes it: an integer, or a type whose
    /// `Display` writes a JSON number.
    pub fn number(&mut self, name: &str, value: impl Display) -> &mut Self {
        let _ = write!(self.member(name), "{value}");
        self
    }

    /// Writes the member `name` holding `value`.
    pub fn boolean(&mut self, name: &str, value: bool) -> &mut Self {
        self.member(name).push_str(literal(value));
        self
    }

    /// Writes the member `name` holding `null`.
    pub fn null(&mut self, name: &str) -> &mut Self {
        self.member(name).push_str("null");
        self
    }

    /// Writes the member `name` holding the JSON value `value`, its text as it is.
    pub fn json(&mut self, name: &str, value: &Json) -> &mut Self {
        self.raw(name, value.as_str())
    }

    /// Writes the member `name` holding `json`, a JSON value's text, as it is: it is not read.
    pub fn raw(&mut self, name: &str, json: &str) -> &mut Self {
        self.member(name).push_str(json);
        self
    }

    /// Writes the member `name` holding `bytes` as a string of padded Base64, encoded straight into the text.
    pub fn base64(&mut self, name: &str, bytes: &[u8]) -> &mut Self {
        quoted_base64(bytes, self.member(name));
        self
    }

    /// Writes the member `name` holding the object `write` writes.
    pub fn object(&mut self, name: &str, write: impl FnOnce(&mut JsonObject<'_>)) -> &mut Self {
        JsonObject::write_on(self.member(name), write);
        self
    }

    /// Writes the member `name` holding the array `write` writes.
    pub fn array(&mut self, name: &str, write: impl FnOnce(&mut JsonArray<'_>)) -> &mut Self {
        JsonArray::write_on(self.member(name), write);
        self
    }

    /// Writes the member `name` holding the object `write` writes, or stops at the error it returns.
    ///
    /// # Errors
    ///
    /// What `write` returns.
    pub fn try_object<E>(
        &mut self,
        name: &str,
        write: impl FnOnce(&mut JsonObject<'_>) -> Result<(), E>,
    ) -> Result<&mut Self, E> {
        JsonObject::write_on(self.member(name), write)?;
        Ok(self)
    }

    /// Writes the member `name` holding the array `write` writes, or stops at the error it returns.
    ///
    /// # Errors
    ///
    /// What `write` returns.
    pub fn try_array<E>(
        &mut self,
        name: &str,
        write: impl FnOnce(&mut JsonArray<'_>) -> Result<(), E>,
    ) -> Result<&mut Self, E> {
        JsonArray::write_on(self.member(name), write)?;
        Ok(self)
    }
}

impl JsonArray<'_> {
    /// The text of the array `write` writes.
    #[must_use]
    pub fn build(write: impl FnOnce(&mut JsonArray<'_>)) -> Str {
        let mut out = String::new();
        JsonArray::write_on(&mut out, write);

        Str::from_owned(out)
    }

    /// The text of the array `write` writes, or the error it stops at.
    ///
    /// # Errors
    ///
    /// What `write` returns; the text written up to it is dropped.
    pub fn try_build<E>(write: impl FnOnce(&mut JsonArray<'_>) -> Result<(), E>) -> Result<Str, E> {
        let mut out = String::new();
        JsonArray::write_on(&mut out, write)?;

        Ok(Str::from_owned(out))
    }

    /// Writes the array `write` writes onto `out`, answering what `write` does.
    fn write_on<R>(out: &mut String, write: impl FnOnce(&mut JsonArray<'_>) -> R) -> R {
        out.push('[');
        let mut array = JsonArray { out, written: false };
        let answer = write(&mut array);
        array.out.push(']');

        answer
    }

    /// Starts the next element, and answers with the text to write it onto.
    fn element(&mut self) -> &mut String {
        if self.written {
            self.out.push(',');
        }
        self.written = true;

        self.out
    }

    /// Writes the string `value`.
    pub fn text(&mut self, value: &str) -> &mut Self {
        escape::write(value, self.element());
        self
    }

    /// Writes the number `value`, as its `Display` writes it: an integer, or a type whose `Display` writes a JSON
    /// number.
    pub fn number(&mut self, value: impl Display) -> &mut Self {
        let _ = write!(self.element(), "{value}");
        self
    }

    /// Writes `value`.
    pub fn boolean(&mut self, value: bool) -> &mut Self {
        self.element().push_str(literal(value));
        self
    }

    /// Writes `null`.
    pub fn null(&mut self) -> &mut Self {
        self.element().push_str("null");
        self
    }

    /// Writes the JSON value `value`, its text as it is.
    pub fn json(&mut self, value: &Json) -> &mut Self {
        self.raw(value.as_str())
    }

    /// Writes `json`, a JSON value's text, as it is: it is not read.
    pub fn raw(&mut self, json: &str) -> &mut Self {
        self.element().push_str(json);
        self
    }

    /// Writes `bytes` as a string of padded Base64, encoded straight into the text.
    pub fn base64(&mut self, bytes: &[u8]) -> &mut Self {
        quoted_base64(bytes, self.element());
        self
    }

    /// Writes the object `write` writes.
    pub fn object(&mut self, write: impl FnOnce(&mut JsonObject<'_>)) -> &mut Self {
        JsonObject::write_on(self.element(), write);
        self
    }

    /// Writes the array `write` writes.
    pub fn array(&mut self, write: impl FnOnce(&mut JsonArray<'_>)) -> &mut Self {
        JsonArray::write_on(self.element(), write);
        self
    }

    /// Writes the object `write` writes, or stops at the error it returns.
    ///
    /// # Errors
    ///
    /// What `write` returns.
    pub fn try_object<E>(&mut self, write: impl FnOnce(&mut JsonObject<'_>) -> Result<(), E>) -> Result<&mut Self, E> {
        JsonObject::write_on(self.element(), write)?;
        Ok(self)
    }

    /// Writes the array `write` writes, or stops at the error it returns.
    ///
    /// # Errors
    ///
    /// What `write` returns.
    pub fn try_array<E>(&mut self, write: impl FnOnce(&mut JsonArray<'_>) -> Result<(), E>) -> Result<&mut Self, E> {
        JsonArray::write_on(self.element(), write)?;
        Ok(self)
    }
}

/// The JSON literal of `value`.
const fn literal(value: bool) -> &'static str {
    if value {
        "true"
    } else {
        "false"
    }
}

/// Appends `bytes` as a JSON string of padded Base64: its alphabet holds nothing JSON escapes, so it is encoded
/// straight between the quotes.
fn quoted_base64(bytes: &[u8], out: &mut String) {
    out.push('"');
    base64::encode(bytes, out);
    out.push('"');
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Budget;

    #[test]
    fn an_object_separates_and_closes_what_it_holds() {
        // Catches a comma before the first member or after the last, a nested list's separators mixed with its
        // owner's, a nested list left open, and a name or a string written unescaped.
        let built = JsonObject::build(|object| {
            object
                .text("a\"", "x\"y\n")
                .array("b", |array| {
                    array.number(1).null().boolean(false).object(|_| {}).array(|inner| {
                        inner.text("z");
                    });
                })
                .number("c", -3_i64)
                .boolean("d", true)
                .null("e")
                .object("f", |inner| {
                    inner.raw("g", "[1]");
                })
                .base64("h", b"hi?");
        });
        assert_eq!(
            built,
            r#"{"a\"":"x\"y\n","b":[1,null,false,{},["z"]],"c":-3,"d":true,"e":null,"f":{"g":[1]},"h":"aGk/"}"#
        );
    }

    #[test]
    fn what_is_built_is_one_json_value() {
        // Catches a builder whose output a JSON reader refuses: an unbalanced bracket, a stray comma, a bare string.
        let mut budget = Budget::new(1 << 12);
        let Ok(value) = Json::parse("{\"k\":[true]}", &mut budget) else {
            panic!("the text is JSON");
        };
        let built = JsonArray::build(|array| {
            array.json(&value).text("\u{1}").number(2.5).base64(&[0xFF]).raw("{}");
        });
        assert!(Json::parse(built.as_str(), &mut budget).is_ok(), "{built}");
        assert_eq!(built, "[{\"k\":[true]},\"\\u0001\",2.5,\"/w==\",{}]");
    }

    #[test]
    fn an_error_stops_the_build() {
        // Catches a fallible nested write whose error is lost, so a half-written value is sent as if whole.
        let built = JsonObject::try_build(|object| {
            object.text("kept", "x");
            object.try_array("stopped", |array| {
                array.number(1);
                Err("refused")
            })?;
            object.text("never", "y");
            Ok(())
        });
        assert_eq!(built, Err("refused"));
    }

    #[test]
    fn bytes_are_the_text_built() {
        // Catches the byte form of a build writing other than the text form does.
        let write = |object: &mut JsonObject<'_>| {
            object.number("n", 1_u8).try_object("o", |inner| {
                inner.boolean("b", true);
                Ok::<(), ()>(())
            })?;
            Ok::<(), ()>(())
        };
        let text = JsonObject::try_build(write);
        let bytes = JsonObject::try_build_bytes(write);
        assert_eq!(bytes.as_deref(), text.as_ref().map(Str::as_bytes));
        assert_eq!(JsonObject::build_bytes(|_| {}), b"{}");
        assert_eq!(JsonArray::try_build(|_| Ok::<(), ()>(())), Ok(Str::from_static("[]")));
    }
}
