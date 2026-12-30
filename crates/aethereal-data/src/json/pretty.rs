//! A value of a read tree written as JSON text for people: a member or an element to a line (ADR-0007).

use super::tree::{Member, Tree, Value};
use super::{Json, JsonError, compact, escape, reader, to_json};
use crate::{Budget, SchemaNodes};
use alloc::string::String;
use alloc::vec::Vec;

/// How many spaces a line is set in for each value it lies within.
const INDENT_SPACES: usize = 2;

/// Spaces, for the indents to be cut from.
const SPACES: &str = "                                                                ";

/// What is still to be written, the next on top.
enum Pending<'tree, 'json> {
    /// A value that lies within `depth` others, whole.
    Value { value: &'tree Value<'json>, depth: usize },
    /// An object member that lies within `depth` values: its name, a colon and a space, and its value.
    Member { member: &'tree Member<'json>, depth: usize },
    /// A comma or a closing bracket.
    Mark(char),
    /// A line's end, and the indent of the next line, which lies within `depth` values.
    Break { depth: usize },
}

/// Appends `value`, a part of `tree`, as JSON text with each member and element on a line of its own.
///
/// An empty array or object stays on its line, no line's end follows the last bracket, and all else is written as
/// `compact::write` writes it. The walk keeps its own stack. An indent grows with the depth, so a short text nested
/// deep is a long one here: what is written is charged to `budget`, an indent before it is written.
fn write<'tree, 'json>(
    tree: &'tree Tree<'json>,
    value: &'tree Value<'json>,
    out: &mut String,
    budget: &mut Budget,
) -> Result<(), JsonError> {
    let mut pending = Vec::from([Pending::Value { value, depth: 0 }]);
    while let Some(next) = pending.pop() {
        let start = out.len();
        match next {
            Pending::Break { depth } => {
                let spaces = depth.saturating_mul(INDENT_SPACES);
                budget.charge(spaces.saturating_add(1))?;
                indent(spaces, out);
                continue;
            }
            Pending::Mark(mark) => out.push(mark),
            Pending::Member { member, depth } => {
                escape::write(&member.name, out);
                out.push_str(": ");
                pending.push(Pending::Value { value: &member.value, depth });
            }
            Pending::Value { value: Value::Array(span), depth } if !tree.elements(*span).is_empty() => {
                out.push('[');
                let elements = tree.elements(*span).iter().map(|value| Pending::Value { value, depth: depth + 1 });
                hold(elements, ']', depth, &mut pending);
            }
            Pending::Value { value: Value::Object(span), depth } if !tree.members(*span).is_empty() => {
                out.push('{');
                let members = tree.members(*span).iter().map(|member| Pending::Member { member, depth: depth + 1 });
                hold(members, '}', depth, &mut pending);
            }
            Pending::Value { value, .. } => compact::write(tree, value, out),
        }
        budget.charge(out.len() - start)?;
    }

    Ok(())
}

/// Leaves `entries` to be written, each on a line of its own, and then `close` on a line that lies within `depth`
/// values.
fn hold<'tree, 'json>(
    entries: impl DoubleEndedIterator<Item = Pending<'tree, 'json>> + ExactSizeIterator,
    close: char,
    depth: usize,
    pending: &mut Vec<Pending<'tree, 'json>>,
) {
    pending.push(Pending::Mark(close));
    pending.push(Pending::Break { depth });
    for (position, entry) in entries.enumerate().rev() {
        pending.push(entry);
        pending.push(Pending::Break { depth: depth + 1 });
        if position > 0 {
            pending.push(Pending::Mark(','));
        }
    }
}

/// Ends a line of `out` and sets the next one `spaces` in.
fn indent(spaces: usize, out: &mut String) {
    out.push('\n');
    let mut left = spaces;
    while left > 0 {
        let run = left.min(SPACES.len());
        out.push_str(&SPACES[..run]);
        left -= run;
    }
}

impl<'json> Tree<'json> {
    /// Appends `value`, a part of this tree, as JSON text for people: each member and element on a line of its own, two
    /// spaces in for each value it lies within, an object's members in name order, and an empty array or object on its
    /// line. No line's end follows it. The text is charged to `budget`, as its indents are not bounded by the length of
    /// the text that was read.
    ///
    /// # Errors
    ///
    /// The budget is spent, with `out` holding what was written until then.
    pub fn write_pretty<'tree>(
        &'tree self,
        value: &'tree Value<'json>,
        out: &mut String,
        budget: &mut Budget,
    ) -> Result<(), JsonError> {
        write(self, value, out, budget)
    }
}

impl Json {
    /// The same value with its text laid out for people, as [`Tree::write_pretty`] writes it. Reading the text and
    /// writing it again are charged to `budget`.
    ///
    /// # Errors
    ///
    /// The budget is spent.
    pub fn pretty(&self, budget: &mut Budget) -> Result<Self, JsonError> {
        let tree = reader::read(self.as_str(), budget)?;
        let mut text = String::new();
        tree.write_pretty(tree.root(), &mut text, budget)?;

        Ok(Self::written(text))
    }
}

/// The JSON of the value `bytes` holds for `schema`, laid out for people: [`to_json`]'s value as [`Json::pretty`]
/// writes it (ADR-0007). A struct's fields are in name order, not declared order. What is written and read on the way
/// is charged to `budget`.
///
/// # Errors
///
/// As [`to_json`], and the budget is spent.
pub fn to_json_pretty(schema: &SchemaNodes, bytes: &[u8], budget: &mut Budget) -> Result<Json, JsonError> {
    let compact = to_json(schema, bytes, budget)?;

    Json::written(compact).pretty(budget)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DecodeError, JsonFault, Plain, Schema, from_json, to_bytes};

    /// `text` laid out for people.
    fn pretty(text: &str) -> Result<String, JsonError> {
        let mut budget = Budget::new(1 << 30);
        let laid_out = Json::parse(text, &mut budget)?.pretty(&mut budget)?;

        Ok(String::from(laid_out.as_str()))
    }

    #[test]
    fn each_member_and_element_has_a_line_and_an_empty_container_none() -> Result<(), JsonError> {
        // Catches a comma on a line of its own or after the last entry, a closing bracket at its entries' indent, and
        // an empty container broken over two lines.
        // Tripwire: files are kept in this layout, so a change of it rewrites each of them.
        let expected = [
            "{",
            "  \"a\": {},",
            "  \"b\": [",
            "    1e400,",
            "    [],",
            "    {",
            "      \"c\": null",
            "    }",
            "  ],",
            "  \"d\": true",
            "}",
        ];
        assert_eq!(pretty("{\"d\":true,\"b\":[1e400,[ ],{\"c\":null}],\"a\":{ }}")?, expected.join("\n"));

        for alone in ["{}", "[]", "null", "\"x\""] {
            assert_eq!(pretty(alone)?, alone);
        }

        Ok(())
    }

    #[test]
    fn strings_are_left_as_they_are() -> Result<(), JsonError> {
        // Catches a layout put inside a string or a name: one that holds brackets, commas, colons, an escaped quote, or
        // a backslash before its closing quote.
        assert_eq!(pretty(r#"{"[k,\"":"{a}: [b],\\"}"#)?, "{\n  \"[k,\\\"\": \"{a}: [b],\\\\\"\n}");

        Ok(())
    }

    #[test]
    fn deep_nesting_is_written_without_recursion() -> Result<(), JsonError> {
        // Catches a recursive writer, whose stack eight thousand levels overflow, and an indent cut short past the
        // spaces it is cut from.
        let depth = 8_000;
        let written = pretty(&["[".repeat(depth), "]".repeat(depth)].concat())?;
        // Each of the lines above and below the innermost has one bracket, a line's end, and its indent.
        assert_eq!(written.len(), 2 * depth * depth);

        Ok(())
    }

    #[test]
    fn indents_are_charged_before_they_are_written() -> Result<(), JsonError> {
        // Catches indents that nobody pays for: a hundred thousand levels, a short text, are twenty gigabytes of them.
        let text = ["[".repeat(100_000), "]".repeat(100_000)].concat();
        let tree = reader::read(&text, &mut Budget::new(1 << 30))?;
        let mut out = String::new();
        let refused = tree.write_pretty(tree.root(), &mut out, &mut Budget::new(4096));
        let fault = refused.map_err(|error| error.fault());
        assert!(matches!(fault, Err(JsonFault::Decode(DecodeError::BudgetExceeded { .. }))), "{fault:?}");
        assert!(out.len() <= 4096, "{} bytes were written", out.len());

        Ok(())
    }

    #[derive(Plain)]
    struct Kept {
        name: String,
        counts: Vec<u64>,
        inner: Option<Json>,
    }

    #[test]
    fn a_value_laid_out_reads_back_to_its_bytes() -> Result<(), JsonError> {
        // Catches a value changed by its layout: an escape lost, or a 64-bit integer's string written as a number.
        let mut budget = Budget::new(1 << 20);
        let kept = Kept {
            name: String::from("a \"b\"\n\u{1}\\"),
            counts: Vec::from([u64::MAX, 0]),
            inner: Some(Json::parse("[{\"x\":[]}]", &mut budget)?),
        };
        let bytes = to_bytes(&kept)?;
        let schema = SchemaNodes::of(&Kept::SHAPE);

        // The `Json` within is kept as its text, so its own layout is what comes back changed.
        let once = from_json(&schema, to_json_pretty(&schema, &bytes, &mut budget)?.as_str(), &mut budget)?;
        assert_eq!(to_json_pretty(&schema, &once, &mut budget)?, to_json_pretty(&schema, &bytes, &mut budget)?);

        let plain = Kept { inner: None, ..kept };
        let bytes = to_bytes(&plain)?;
        assert_eq!(from_json(&schema, to_json_pretty(&schema, &bytes, &mut budget)?.as_str(), &mut budget)?, bytes);

        Ok(())
    }
}
