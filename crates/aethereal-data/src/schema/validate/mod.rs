//! Whether bytes hold one value of a schema, checked by walking the schema over them without building the value
//! (ADR-0002, ADR-0003).

#[cfg(test)]
mod tests;

use super::DEPTH_LIMIT;
use crate::plain::{read_array, read_count, read_selector, take_bytes};
use crate::{Budget, DecodeError, FieldsNode, Integer, SchemaFault, SchemaNode, SchemaNodes};
use alloc::vec::Vec;
use core::str::from_utf8;

impl SchemaNodes {
    /// Checks that `bytes` hold exactly one value of this schema as plain data writes it (ADR-0002), without building
    /// the value: what a writer that holds no Rust type of the value is held to before its bytes are kept as one.
    ///
    /// Every rule the shapes state is checked: a boolean or an option's marker is `0` or `1`, a string's bytes and a
    /// JSON value's text are UTF-8, a selector names one of its enum's variants, a set's elements and a map's keys are
    /// in strictly ascending key order, every count is followed by what it counts, and nothing is left over. A rule a
    /// type adds to its shape is its own decoder's, which the schema does not state, and is not checked: a kind name's
    /// grammar, a non-zero integer's zero, or a JSON value's text being one JSON value (ADR-0004, ADR-0038).
    ///
    /// The walk keeps its steps on a stack of its own and follows the schema no deeper than
    /// [`DEPTH_LIMIT`](crate::schema::DEPTH_LIMIT) nodes below its root. A run of values whose bytes are all of one
    /// width and may hold anything, such as the integers of a vector, is stepped over at once; every other value is a
    /// step. Each step, and each value of a run stepped over at once, is charged one byte of `budget`, so the work is
    /// bounded by the budget whatever the counts in the bytes claim, and a count a decode would refuse to allocate for
    /// is refused here too.
    ///
    /// # Errors
    ///
    /// The first rule the bytes break, as the [`DecodeError`] a decode of them would refuse them with; the budget
    /// spent, as [`DecodeError::BudgetExceeded`]; and a node past the schema's nodes or deeper than the walk follows,
    /// as [`DecodeError::InvalidSchema`].
    pub fn validate_bytes(&self, bytes: &[u8], budget: &mut Budget) -> Result<(), DecodeError> {
        let spans = spans(self);
        let mut walk = Walk { schema: self, spans: &spans, input: bytes, budget };
        walk.value(self.count().saturating_sub(1))?;
        walk.finish()
    }
}

/// Whether the values of a node may be stepped over by their width alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Span {
    /// Every value takes this many bytes, and any bytes of that many are one: integers and floats, and arrays,
    /// structs, and tuples of nothing else. A width past what any input could hold saturates.
    Any(u64),
    /// A value's bytes are read to find where it ends or whether it is one.
    Read,
}

/// The shape a set's element or a map's key comes down to, through any structs of one field (ADR-0002).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KeyShape {
    /// An integer of this width.
    Integer(Integer),
    /// A count, then that many bytes of UTF-8.
    String,
    /// A count, then that many bytes.
    Bytes,
    /// This many bytes, with no count.
    ByteArray(u32),
}

/// A key's place in ADR-0002's order. Every key of one set or map is the same case.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum KeyOrder<'input> {
    /// An integer key, by its value.
    Number(i128),
    /// A string, bytes, or byte-array key, by its bytes.
    Bytes(&'input [u8]),
}

/// One step of the walk still to take.
#[derive(Debug, Clone, Copy)]
enum Step<'input> {
    /// One value of the node at `node`, `level` nodes below the root.
    One {
        /// The node.
        node: u32,
        /// How many nodes below the root it lies.
        level: u32,
    },
    /// `left` more values of the node at `node`, one after another.
    Many {
        /// The node.
        node: u32,
        /// How many nodes below the root it lies.
        level: u32,
        /// How many values are still to come.
        left: u32,
    },
    /// `left` more elements of a set, each after `after` in key order.
    Elements {
        /// The shape of each element.
        key: KeyShape,
        /// How many elements are still to come.
        left: u32,
        /// The element before them.
        after: KeyOrder<'input>,
    },
    /// `left` more key and value pairs of a map, each key after `after` in key order.
    Pairs {
        /// The shape of each key.
        key: KeyShape,
        /// The node of each value.
        value: u32,
        /// How many nodes below the root the value lies.
        level: u32,
        /// How many pairs are still to come.
        left: u32,
        /// The key before them.
        after: KeyOrder<'input>,
    },
}

/// A walk over bytes by a schema that checks each value as it steps over it.
struct Walk<'schema, 'input, 'budget> {
    schema: &'schema SchemaNodes,
    spans: &'schema [Span],
    input: &'input [u8],
    budget: &'budget mut Budget,
}

impl<'schema, 'input> Walk<'schema, 'input, '_> {
    /// Steps over one value of the node at `node`, the walk's root, and everything inside it.
    fn value(&mut self, node: u32) -> Result<(), DecodeError> {
        let mut steps = Vec::from([Step::One { node, level: 0 }]);
        while let Some(step) = steps.pop() {
            self.budget.charge(1)?;
            match step {
                Step::One { node, level } => self.one(node, level, &mut steps)?,
                Step::Many { node, level, left } => self.many(node, level, left, &mut steps)?,
                Step::Elements { key, left, after } => self.elements(key, left, after, &mut steps)?,
                Step::Pairs { key, value, level, left, after } => {
                    self.pairs(key, value, level, left, after, &mut steps)?;
                }
            }
        }

        Ok(())
    }

    /// Refuses bytes left over after the value.
    fn finish(self) -> Result<(), DecodeError> {
        let count = self.input.len();
        if count == 0 {
            Ok(())
        } else {
            Err(DecodeError::TrailingBytes { count })
        }
    }

    /// Checks one value of the node at `node`, `level` nodes below the root, or what of it decides whether it is one
    /// and where it ends, leaving what it holds on `steps`.
    fn one(&mut self, node: u32, level: u32, steps: &mut Vec<Step<'input>>) -> Result<(), DecodeError> {
        if level > DEPTH_LIMIT {
            return Err(DecodeError::InvalidSchema { node, fault: SchemaFault::TooDeep });
        }

        if let Span::Any(bytes) = self.span(node)? {
            return self.take(bytes);
        }

        let below = level + 1;
        match self.node(node)? {
            // Each of these may hold any bytes of its width, so it was stepped over above.
            SchemaNode::Integer(_) | SchemaNode::Float(_) => {}
            SchemaNode::Boolean => {
                let [byte] = read_array::<1>(&mut self.input)?;
                if byte > 1 {
                    return Err(DecodeError::InvalidBoolean(byte));
                }
            }
            SchemaNode::String | SchemaNode::Json => {
                let text = self.counted()?;
                from_utf8(text).map_err(|_| DecodeError::InvalidUtf8)?;
            }
            SchemaNode::Bytes => {
                self.counted()?;
            }
            SchemaNode::Option(child) => {
                let [marker] = read_array::<1>(&mut self.input)?;
                match marker {
                    0 => {}
                    1 => steps.push(Step::One { node: *child, level: below }),
                    other => return Err(DecodeError::InvalidOption(other)),
                }
            }
            SchemaNode::Sequence(element) => {
                let left = read_count(&mut self.input)?;
                steps.push(Step::Many { node: *element, level: below, left });
            }
            SchemaNode::Array { element, length } => {
                steps.push(Step::Many { node: *element, level: below, left: *length });
            }
            SchemaNode::Set(element) => {
                let key = self.key_shape(*element, below)?;
                let count = read_count(&mut self.input)?;
                if let Some(left) = count.checked_sub(1) {
                    let after = self.key(key)?;
                    steps.push(Step::Elements { key, left, after });
                }
            }
            SchemaNode::Map { key, value } => {
                let key = self.key_shape(*key, below)?;
                let count = read_count(&mut self.input)?;
                if let Some(left) = count.checked_sub(1) {
                    let after = self.key(key)?;
                    steps.push(Step::Pairs { key, value: *value, level: below, left, after });
                    steps.push(Step::One { node: *value, level: below });
                }
            }
            SchemaNode::Reference { written, .. } => steps.push(Step::One { node: *written, level: below }),
            SchemaNode::Struct { fields, .. } => {
                steps.extend(fields.iter().rev().map(|field| Step::One { node: field.shape, level: below }));
            }
            SchemaNode::Tuple { elements } => {
                steps.extend(elements.iter().rev().map(|element| Step::One { node: *element, level: below }));
            }
            SchemaNode::Enum { variants, .. } => {
                let selector = read_selector(&mut self.input)?;
                let Some(variant) = variants.iter().find(|variant| variant.selector == selector) else {
                    return Err(DecodeError::InvalidSelector { name: "named by a schema", selector });
                };
                match &variant.fields {
                    FieldsNode::Named(named) => {
                        steps.extend(named.iter().rev().map(|field| Step::One { node: field.shape, level: below }));
                    }
                    FieldsNode::Unnamed(shapes) => {
                        steps.extend(shapes.iter().rev().map(|shape| Step::One { node: *shape, level: below }));
                    }
                }
            }
        }

        Ok(())
    }

    /// Checks `left` values of the node at `node`: all at once when any bytes of their width are one, otherwise the
    /// next one, leaving the rest on `steps`.
    fn many(&mut self, node: u32, level: u32, left: u32, steps: &mut Vec<Step<'input>>) -> Result<(), DecodeError> {
        // A run stepped over at once is still charged for each of its values, as a decode of it is.
        if let Span::Any(each) = self.span(node)? {
            self.budget.charge(left as usize)?;
            return self.take(each.saturating_mul(u64::from(left)));
        }

        if let Some(rest) = left.checked_sub(1) {
            steps.push(Step::Many { node, level, left: rest });
            steps.push(Step::One { node, level });
        }

        Ok(())
    }

    /// Checks the next of `left` elements of a set, each after `after` in key order, leaving the rest on `steps`.
    fn elements(
        &mut self,
        key: KeyShape,
        left: u32,
        after: KeyOrder<'input>,
        steps: &mut Vec<Step<'input>>,
    ) -> Result<(), DecodeError> {
        if let Some(rest) = left.checked_sub(1) {
            let next = self.key_after(key, after)?;
            steps.push(Step::Elements { key, left: rest, after: next });
        }

        Ok(())
    }

    /// Checks the next key of `left` pairs of a map, each key after `after` in key order, leaving its value and the
    /// rest on `steps`.
    fn pairs(
        &mut self,
        key: KeyShape,
        value: u32,
        level: u32,
        left: u32,
        after: KeyOrder<'input>,
        steps: &mut Vec<Step<'input>>,
    ) -> Result<(), DecodeError> {
        if let Some(rest) = left.checked_sub(1) {
            let next = self.key_after(key, after)?;
            steps.push(Step::Pairs { key, value, level, left: rest, after: next });
            steps.push(Step::One { node: value, level });
        }

        Ok(())
    }

    /// Reads the next key of `key`'s shape, refusing it unless it comes after `after` in key order.
    fn key_after(&mut self, key: KeyShape, after: KeyOrder<'input>) -> Result<KeyOrder<'input>, DecodeError> {
        let next = self.key(key)?;
        if next <= after {
            return Err(DecodeError::KeyOrder);
        }

        Ok(next)
    }

    /// Reads a key of `shape`, and answers with its place in key order.
    fn key(&mut self, shape: KeyShape) -> Result<KeyOrder<'input>, DecodeError> {
        match shape {
            KeyShape::Integer(kind) => Ok(KeyOrder::Number(integer(kind, &mut self.input)?)),
            KeyShape::String => {
                let text = self.counted()?;
                from_utf8(text).map_err(|_| DecodeError::InvalidUtf8)?;
                Ok(KeyOrder::Bytes(text))
            }
            KeyShape::Bytes => Ok(KeyOrder::Bytes(self.counted()?)),
            KeyShape::ByteArray(length) => Ok(KeyOrder::Bytes(take_bytes(&mut self.input, length as usize)?)),
        }
    }

    /// The key shape of the node at `node`, `level` nodes below the root, following structs of one field.
    fn key_shape(&self, mut node: u32, mut level: u32) -> Result<KeyShape, DecodeError> {
        loop {
            if level > DEPTH_LIMIT {
                return Err(DecodeError::InvalidSchema { node, fault: SchemaFault::TooDeep });
            }

            let not_key = DecodeError::InvalidSchema { node, fault: SchemaFault::KeyShape };
            match self.node(node)? {
                SchemaNode::Integer(kind) => return Ok(KeyShape::Integer(*kind)),
                SchemaNode::String => return Ok(KeyShape::String),
                SchemaNode::Bytes => return Ok(KeyShape::Bytes),
                SchemaNode::Array { element, length } => {
                    let is_byte = self.node(*element)? == &SchemaNode::Integer(Integer::U8);
                    return if is_byte {
                        Ok(KeyShape::ByteArray(*length))
                    } else {
                        Err(not_key)
                    };
                }
                SchemaNode::Struct { fields, .. } => {
                    let [field] = fields.as_slice() else {
                        return Err(not_key);
                    };
                    node = field.shape;
                    level += 1;
                }
                SchemaNode::Boolean
                | SchemaNode::Float(_)
                | SchemaNode::Json
                | SchemaNode::Option(_)
                | SchemaNode::Sequence(_)
                | SchemaNode::Set(_)
                | SchemaNode::Map { .. }
                | SchemaNode::Tuple { .. }
                | SchemaNode::Enum { .. }
                | SchemaNode::Reference { .. } => return Err(not_key),
            }
        }
    }

    /// Takes a count, then that many bytes, and answers with the bytes.
    fn counted(&mut self) -> Result<&'input [u8], DecodeError> {
        let count = read_count(&mut self.input)?;
        take_bytes(&mut self.input, count as usize)
    }

    /// Whether values of the node at `index` may be stepped over by their width.
    fn span(&self, index: u32) -> Result<Span, DecodeError> {
        self.spans.get(index as usize).copied().ok_or_else(|| unknown(index))
    }

    /// The node at `index`.
    fn node(&self, index: u32) -> Result<&'schema SchemaNode, DecodeError> {
        self.schema.node(index).ok_or_else(|| unknown(index))
    }

    /// Takes `bytes` bytes off the front of the input.
    fn take(&mut self, bytes: u64) -> Result<(), DecodeError> {
        let count = usize::try_from(bytes).unwrap_or(usize::MAX);
        take_bytes(&mut self.input, count)?;

        Ok(())
    }
}

/// The refusal of an index past the schema's nodes, which a flat schema never names (ADR-0003).
const fn unknown(index: u32) -> DecodeError {
    DecodeError::InvalidSchema { node: index, fault: SchemaFault::ForwardReference }
}

/// The integer of `kind` at the front of `input`, by its value (ADR-0002: its width, little-endian).
fn integer(kind: Integer, input: &mut &[u8]) -> Result<i128, DecodeError> {
    let value = match kind {
        Integer::U8 => i128::from(u8::from_le_bytes(read_array(input)?)),
        Integer::U16 => i128::from(u16::from_le_bytes(read_array(input)?)),
        Integer::U32 => i128::from(u32::from_le_bytes(read_array(input)?)),
        Integer::U64 => i128::from(u64::from_le_bytes(read_array(input)?)),
        Integer::I8 => i128::from(i8::from_le_bytes(read_array(input)?)),
        Integer::I16 => i128::from(i16::from_le_bytes(read_array(input)?)),
        Integer::I32 => i128::from(i32::from_le_bytes(read_array(input)?)),
        Integer::I64 => i128::from(i64::from_le_bytes(read_array(input)?)),
    };

    Ok(value)
}

/// Whether the values of each node of `schema` may be stepped over by their width, in stored order, the root last.
fn spans(schema: &SchemaNodes) -> Vec<Span> {
    let mut spans = Vec::new();
    for node in schema.earlier() {
        let span = span_of(node, &spans);
        spans.push(span);
    }
    let root = span_of(schema.root(), &spans);
    spans.push(root);

    spans
}

/// Whether the values of `node` may be stepped over by their width, given the span of every node before it.
fn span_of(node: &SchemaNode, earlier: &[Span]) -> Span {
    match node {
        SchemaNode::Integer(kind) => Span::Any(kind.bytes()),
        SchemaNode::Float(kind) => Span::Any(kind.bytes()),
        SchemaNode::Boolean
        | SchemaNode::String
        | SchemaNode::Bytes
        | SchemaNode::Json
        | SchemaNode::Option(_)
        | SchemaNode::Sequence(_)
        | SchemaNode::Set(_)
        | SchemaNode::Map { .. }
        | SchemaNode::Enum { .. } => Span::Read,
        SchemaNode::Reference { written, .. } => span_at(earlier, *written),
        SchemaNode::Array { element, length } => match span_at(earlier, *element) {
            Span::Any(each) => Span::Any(each.saturating_mul(u64::from(*length))),
            Span::Read if *length == 0 => Span::Any(0),
            Span::Read => Span::Read,
        },
        SchemaNode::Struct { fields, .. } => {
            fields.iter().map(|field| span_at(earlier, field.shape)).fold(Span::Any(0), add)
        }
        SchemaNode::Tuple { elements } => {
            elements.iter().map(|element| span_at(earlier, *element)).fold(Span::Any(0), add)
        }
    }
}

/// The span of the node at `index` among `earlier`: one past them is read, and the walk refuses it when it gets there.
fn span_at(earlier: &[Span], index: u32) -> Span {
    earlier.get(index as usize).copied().unwrap_or(Span::Read)
}

/// The span of one value of each span, one after the other.
const fn add(first: Span, second: Span) -> Span {
    let Span::Any(first) = first else {
        return Span::Read;
    };
    let Span::Any(second) = second else {
        return Span::Read;
    };

    Span::Any(first.saturating_add(second))
}
