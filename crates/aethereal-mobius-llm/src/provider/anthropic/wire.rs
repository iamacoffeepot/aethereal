//! JSON as the Messages API reads it, written as text: a list's separators, numbers, and the sampling parameters held
//! in thousandths written as the decimals they stand for, with no float between.

use aethereal_data::{Budget, write_json_string};
use alloc::string::String;
use core::fmt::{Display, Write as _};

/// The budget a JSON text of `bytes` bytes is read under, per byte of it: a value read is charged a member's size, and
/// the densest text holds a value in every two bytes.
const BUDGET_PER_BYTE: usize = 64;

/// The least budget a JSON text is read under, so a short text of short strings reads.
const LEAST_BUDGET_BYTES: usize = 1 << 12;

/// The budget the JSON text `text` is read under: enough for any text of its length.
pub(super) fn budget_for(text: &str) -> Budget {
    Budget::new(text.len().saturating_mul(BUDGET_PER_BYTE).max(LEAST_BUDGET_BYTES))
}

/// The members of a JSON object or the elements of an array being written onto a string, each after the first set
/// apart by a comma.
pub(super) struct List<'out> {
    out: &'out mut String,
    close: char,
    written: usize,
}

impl<'out> List<'out> {
    /// An object, opened on `out`.
    pub(super) fn object(out: &'out mut String) -> Self {
        out.push('{');
        Self { out, close: '}', written: 0 }
    }

    /// An array, opened on `out`.
    pub(super) fn array(out: &'out mut String) -> Self {
        out.push('[');
        Self { out, close: ']', written: 0 }
    }

    /// Starts the next element, and answers with the string to write it onto.
    pub(super) fn element(&mut self) -> &mut String {
        if self.written > 0 {
            self.out.push(',');
        }
        self.written += 1;

        self.out
    }

    /// Starts the member `name`, and answers with the string to write its value onto.
    pub(super) fn member(&mut self, name: &str) -> &mut String {
        let out = self.element();
        write_json_string(name, out);
        out.push(':');

        out
    }

    /// Writes the member `name` holding the string `text`.
    pub(super) fn string(&mut self, name: &str, text: &str) {
        write_json_string(text, self.member(name));
    }

    /// Writes the member `name` holding the number `value`, an integer.
    pub(super) fn integer(&mut self, name: &str, value: impl Display) {
        let _ = write!(self.member(name), "{value}");
    }

    /// Writes the member `name` holding `json`, a JSON value's text, as it is.
    pub(super) fn raw(&mut self, name: &str, json: &str) {
        self.member(name).push_str(json);
    }

    /// Closes the list.
    pub(super) fn close(self) {
        self.out.push(self.close);
    }
}

/// Writes `millis` thousandths as the decimal they stand for, with no trailing zero and no float between: `700` is
/// `0.7`, `25` is `0.025`, `1000` is `1`.
pub(super) fn write_millis(millis: u32, out: &mut String) {
    let whole = millis / 1000;
    let fraction = millis % 1000;
    if fraction == 0 {
        let _ = write!(out, "{whole}");
        return;
    }

    let mut digits = String::new();
    let _ = write!(digits, "{fraction:03}");
    let _ = write!(out, "{whole}.{}", digits.trim_end_matches('0'));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `millis` written as a decimal.
    fn millis(millis: u32) -> String {
        let mut out = String::new();
        write_millis(millis, &mut out);
        out
    }

    #[test]
    fn thousandths_are_written_as_their_shortest_decimal() {
        // Catches a fraction written without its leading zeros (`0.25` for `25`), trailing zeros kept, a whole number
        // written with a point, and a carry lost past one.
        assert_eq!(millis(700), "0.7");
        assert_eq!(millis(25), "0.025");
        assert_eq!(millis(250), "0.25");
        assert_eq!(millis(1000), "1");
        assert_eq!(millis(0), "0");
        assert_eq!(millis(1500), "1.5");
        assert_eq!(millis(1001), "1.001");
        assert_eq!(millis(u32::MAX), "4294967.295");
    }

    #[test]
    fn a_list_separates_what_it_holds() {
        // Catches a comma before the first member or after the last, and a nested list's separators mixed with its
        // owner's.
        let mut out = String::new();
        let mut object = List::object(&mut out);
        object.string("a", "x\"y");
        let mut array = List::array(object.member("b"));
        array.element().push('1');
        array.element().push('2');
        array.close();
        object.integer("c", 3_u32);
        object.close();
        assert_eq!(out, r#"{"a":"x\"y","b":[1,2],"c":3}"#);
    }
}
