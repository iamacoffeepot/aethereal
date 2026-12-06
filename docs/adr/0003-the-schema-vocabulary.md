# ADR-0003: The schema vocabulary

- **Status:** Accepted
- **Date:** 2026-10-11

## Context

The bytes of ADR-0002 do not say what they are. Something has to describe a value's shape as data, for three users: a codec in another language that reads and writes the bytes, a tool that shows a value as JSON and builds one from JSON, and the engine, which names a kind of mail by its shape. A **schema** is that description.

The set of shapes a schema can describe is the **vocabulary**. Every codec in every language implements all of it, so each shape in it is a cost paid once per language. The rule for what belongs:

> A shape is in the vocabulary only if any language's codec must understand it to read the bytes. A Rust type that is laid out like a shape already in the vocabulary is that shape, not a new one.

`Box<T>` shows the rule at work. Its bytes are `T`'s bytes, so a reader in another language never sees it: a `Box<T>` is `T`'s shape and adds nothing to the vocabulary. In Rust it says only that the value is kept on the heap and not inline in the structure that holds it. What a `Box` makes possible in Rust is a type that contains itself, and with that a schema that refers back to itself, which every codec would then have to follow. The vocabulary has no such shape.

## Decision

**The vocabulary** is the twelve shapes of ADR-0002, and nothing else:

```rust
pub enum Shape {
    Boolean,
    Integer(Integer),                                   // U8, U16, U32, U64, I8, I16, I32, I64
    Float(Float),                                       // F32, F64
    String,
    Bytes,
    Option(&'static Shape),
    Sequence(&'static Shape),
    Array { element: &'static Shape, length: u32 },
    Map { key: &'static Shape, value: &'static Shape },
    Struct { name: &'static str, fields: &'static [Field] },
    Tuple { elements: &'static [Shape] },
    Enum { name: &'static str, variants: &'static [Variant] },
}

pub struct Field {
    pub name: &'static str,
    pub shape: Shape,
}

pub struct Variant {
    pub name: &'static str,
    pub selector: u32,
    pub fields: Fields,
}

pub enum Fields {
    Named(&'static [Field]),
    Unnamed(&'static [Shape]),
}
```

`Json`, a JSON value carried as its text, was added to the vocabulary by ADR-0038. `Set(&'static Shape)` / `SchemaNode::Set(u32)` was added so sets (`BTreeSet`, `HashSet`) carry their key-order and uniqueness invariant into schemas, JSON conversion (`from_json` sorts and refuses duplicates), and JSON Schema (`uniqueItems: true`).

Two shapes add no bytes of their own and say what bytes written as another shape are. `Reference { written, protocol }` / `SchemaNode::Reference { written: u32, protocol: Vec<Answered> }` is a reference to an actor, proven to take a protocol (ADR-0006, ADR-0016). `Link { written: &'static Shape, kind: Option<KindKey> }` / `SchemaNode::Link { written: u32, kind: Option<KindKey> }` is a link to content: a reference to a stored artifact (ADR-0063). Each is written exactly as `written` is, so a codec in another language reads one as its `written` shape and needs nothing more; JSON writes it as `written` too, and it is a map's key or a set's element wherever `written` is a key shape. Its other half is what it is to the engine. A link's `kind` is `Some` of the key of the kind it links to, for a link typed by its target (`Ref<K>`), or `None` for a link whose bytes name their kind themselves (`ErasedRef`). It names the target by its key, never by its shape, so a kind that links to itself, or to a kind that links back, is a finite tree: the key of a kind named by its name does not depend on its shape (ADR-0006). A kind keyed by its id cannot link to itself, as its key is computed from the shape that would hold it, and the compiler refuses the cycle. Each is last in its enum, after `Set`, so every selector before it is kept.

A struct with unnamed fields (`struct Pair(u32, u32)`) is `Struct` with fields named by position, `"0"` and `"1"`. A variant with no fields is `Unnamed(&[])`.

A `Map`'s key is one of the key shapes ADR-0002 lists: an integer, a string, bytes, an array of bytes, or a struct of exactly one such field. A schema with any other key is not a schema.

Names are part of a schema and not part of the bytes. They exist for the readers that need them: JSON, tools, and error messages.

**A type states its schema as a constant:**

```rust
pub trait Schema {
    const SHAPE: Shape;
}
```

A constant, so that anything computed from a schema can be computed at compile time. A constant cannot refer to itself, so the compiler refuses a recursive type here with no rule of ours.

**No shape contains itself.** A schema is a finite tree. Data shaped like a tree or a graph is written flat, as a sequence of nodes that name each other by index:

```rust
struct Expression { nodes: Vec<Node> }                  // the last node is the root
enum Node { Number(i64), Add(u32, u32) }                // indices into `nodes`
```

A decoder's nesting is therefore bounded by the type being decoded and never by the input.

**A schema that travels is itself flat.** A schema sent to a tool or another engine is plain data like any other, so it follows its own rule: a sequence of nodes, each naming its children by index, children before parents, the root last.

```rust
pub struct SchemaNodes { nodes: Vec<SchemaNode> }

pub enum SchemaNode {
    Boolean,
    Integer(Integer),
    Float(Float),
    String,
    Bytes,
    Option(u32),
    Sequence(u32),
    Array { element: u32, length: u32 },
    Map { key: u32, value: u32 },
    Struct { name: String, fields: Vec<FieldNode> },
    Tuple { elements: Vec<u32> },
    Enum { name: String, variants: Vec<VariantNode> },
}
```

A `FieldNode` is a field's name and the index of its shape. It is built by walking a `Shape`, and equal shapes share one node. A decoder refuses a node that names an index at or above its own, so a received schema is a finite tree by the same check that reads it. It refuses a struct or a variant with two fields of one name, and an enum with two variants of one name or of one selector, since a reader finds a field by its name and a variant by either. It refuses a map whose key is not a key shape, a node equal to an earlier one, and a node other than the root that no later node names, so a schema has one flat form.

There are two forms because there are two places a schema lives: `Shape` in a compiled program, where nothing can be allocated, and `SchemaNodes` in bytes, where nothing can be a reference.

**Bytes are checked against a schema without their type.** `SchemaNodes::validate_bytes(&self, bytes: &[u8], budget: &mut Budget) -> Result<(), DecodeError>` answers whether `bytes` hold exactly one value of the schema as ADR-0002 lays it out, without building the value: a boolean or an option's marker is `0` or `1`, a string's bytes and a JSON value's text are UTF-8, a selector names a variant, a set's elements and a map's keys are in strictly ascending key order, every count is followed by what it counts, and nothing is left over. Each refusal is the `DecodeError` a decode of the bytes would refuse them with. A rule a type adds to its shape (ADR-0004), such as a kind name's grammar or a JSON value's text being one value (ADR-0038), is its decoder's and not the schema's, and is not checked, so the check is the same in every build whatever features it has. The walk keeps its steps on a stack of its own, follows a schema no deeper than `DEPTH_LIMIT` nodes below its root, and steps over a run of values that take one width and may hold any bytes (integers, floats, and arrays, structs, and tuples of them) at once; each step, and each value of such a run, is charged one byte of the budget, so a count that claims four billion values of nothing is refused rather than walked. It is what a writer that holds a kind's schema but not its Rust type is held to before its bytes are kept as a value of the kind (ADR-0063).

**Links are found by the same walk.** `SchemaNodes::validate_links(&self, bytes: &[u8], budget: &mut Budget, visit: impl FnMut(Option<KindKey>, &[u8]) -> Result<(), E>) -> Result<(), E>`, for any `E: From<DecodeError>`, checks `bytes` as `validate_bytes` does and hands `visit` each link the value holds: its `kind` and the bytes it is written as, in the order the links lie in the bytes, wherever they lie (a struct, a tuple, an array, a sequence, an option, a variant, a set's element, a map's key or value). A run of values is stepped over at once only when it holds no link, so none is passed over, and every link a key is written as, through structs of one field, is handed over with the key's bytes. A link is handed over once its bytes are read, so one link written as a value that holds another comes after it. The walk stops at the first error `visit` answers with. It is how a writer holding no Rust type is held to the references its bytes cite (ADR-0063).

## Consequences

- A codec in another language implements twelve shapes and is complete.
- Recursive types cannot be described, so they cannot be plain data. An author flattens them. A `Box` does not change this: its shape is its contents' shape, so a type that contains itself through one is a constant that refers to itself, and the compiler refuses it.
- Field docs, units, and display hints are not in the vocabulary. They can be added as a parallel description without changing a schema, and they enter with the first tool that reads them.
- 128-bit integers are not in the vocabulary, since several languages have none. A value that needs 128 bits is an array of 16 bytes.
- The size of an integer in the vocabulary is always stated. A machine-sized integer (`usize`) has no shape.
- Names inside a schema take no part in what makes two kinds the same kind. That is ADR-0006's decision, and it rests on names being absent from the bytes.

## Alternatives considered

- **One recursive form with boxed children.** One type for both places, at the cost of a recursive wire type, a nesting limit in every decoder, and the one type in plain data that contains itself.
- **A schema built by a function at run time.** Simpler to write than constants, and it gives up computing anything from a schema at compile time.
- **A larger vocabulary (durations, characters, wide integers).** Each is expressible as a shape already present, so each would be a cost in every language for no new capability. Sets (`Shape::Set`) were later added because their wire invariant (strictly ascending key order with no duplicates) cannot be enforced by a writer that sees only `Sequence`.
